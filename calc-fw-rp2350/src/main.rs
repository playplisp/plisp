//! RP2350 board crate — owned by lane D2. Thin Embassy wiring of embassy-rp GPIO/I2C/UART into
//! calc-device + calc-core (docs/CONTRACTS.md §7.4, serial contract §8, shell §15).
//! Build-and-link only until the Pico 2 + Debug Probe arrive (then: probe-rs).
//!
//! Pins (calc_device::pins): matrix rows GP6-GP10 (driven LOW only while selected, otherwise
//! released: input with pull-up; `calc_fw_rp2350::rowpin`, WS-FW-4), cols GP11-GP16 (in, pull-up);
//! encoder A/B/switch GP17-GP19 (in, pull-up); SSD1306 on I2C0
//! (GP4 SDA, GP5 SCL, 0x3C); UART0 GP0 TX / GP1 RX at 115200. UART RX is a test-only key injector.
//!
//! # Shape (docs/CONTRACTS.md §14.7, §15.9)
//!
//! * `wheel_task` runs in the interrupt executor (SWI_IRQ_1, priority P2), above the thread-mode
//!   executor that runs `main`. Every 1 ms it samples A, B and the switch into a
//!   `WheelRecognizer` (Embassy time is its clock) and the C key into `CScan`. The recognizer needs
//!   that priority: an evaluation, a ~12 ms display flush or a ~50 ms flash erase in `main` must
//!   not stall the debounce, the 600 ms long press or the quadrature decode. (The flash erase
//!   still pauses it: embassy-rp erases inside a critical section, which also masks this
//!   interrupt, so a gesture edge inside that window is seen late; see `fwsvc.rs`.)
//! * Gestures cross to `main` through the `GESTURES` channel. `main` owns the `Shell` around the
//!   Clojure Calculator (CLC1-T9); the shell and its evaluator hold clones of one `Shared<FlashServices>`.
//! * A4 (§15.9 rule 2): when the recognizer fires `LongPress` while `BUSY` (the shell is inside
//!   an `input` / `gesture` call, i.e. maybe evaluating), the task raises `WHEEL_CANCEL`;
//!   `cancel_requested` returns true, the evaluation aborts with "cancelled", and the queued
//!   `LongPress` then opens the menu.
//! * The shell is ticked every `FRAME_MS`. Each pass draws into a `FrameBuf`; the slow I2C flush
//!   runs only when the picture differs from the one on the panel.
//!
//! # Boards and builds (WS-FW-2)
//!
//! * Default: the SSD1306 OLED above, 128x32. Unchanged by WS-FW-2.
//! * `board-pb1`: the perfboard handheld P-CALC-PB1 (`hw/perfboard-calc/`). The display is the
//!   NHD-C12864FA (ST7565R, `calc_fw_rp2350::st7565`) on SPI0: SCK GP2, TX GP3, A0 GP4, CS1B GP5,
//!   /RES GP28 (`calc_fw_rp2350::pb1`), 128x64, and the renderer gets the panel's pixel pitch
//!   (`calc_device::display_caps`, CADR-0048). Nothing uses I2C0 or GP4/GP5 as I2C.
//! * `panel-test` (implies `board-pb1`): the display test image and a contrast cycle, nothing else
//!   (PANEL-TEST.md). It never touches the flash store, the keys or the wheel.
//! * `board-frankenplisp` (WS-FW-24, `calc_fw_rp2350::frankenplisp`): the RP2350B board with the Sharp
//!   LS027B7DH01A on SPI0 (SCK GP22, SI GP23, SCS GP21, DISP GP9) and UART0 on GP28/GP29. The shell
//!   is drawn at 200x120 and doubled. The hand-wired keys and the three-button wheel are read in `keys`;
//!   a key that is not wired reads as not pressed. No I2C or pads are started. The amp's shutdown (GP11)
//!   is held low (not in the demo image, which has sound). `fwsvc::alive` keeps the panel's VCOM moving.
#![no_std]
#![no_main]
// The panel test has its own `main`; the calculator's tasks and helpers are not used there.
#![cfg_attr(feature = "panel-test", allow(dead_code, unused_imports))]

#[cfg(all(feature = "board-pb1", feature = "board-frankenplisp"))]
compile_error!("choose one board: `board-pb1` or `board-frankenplisp`");
// `sleep::enter` drives GP6..GP10 (GP9 is the panel's DISP here) and stops the clocks.
#[cfg(all(feature = "true-sleep", feature = "board-frankenplisp"))]
compile_error!("`true-sleep` does not support `board-frankenplisp`");
#[cfg(all(feature = "fw1-savestorm", feature = "board-frankenplisp"))]
compile_error!("`fw1-savestorm` does not support `board-frankenplisp`");

extern crate alloc;

#[cfg(all(feature = "demo-reel", not(feature = "board-frankenplisp")))]
compile_error!("`demo-reel` is for `board-frankenplisp`");

mod crash;
#[cfg(feature = "board-frankenplisp")]
mod keys;
#[cfg(feature = "demo-reel")]
mod panel_dma;
#[cfg(feature = "profile")]
mod profile;
#[cfg(feature = "demo-reel")]
mod sound;
#[cfg(feature = "demo-reel")]
mod usb;
#[cfg(feature = "demo-reel")]
mod xip;
mod fwsvc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use calc_core::app::AppId;
use calc_core::shell::Shell;
use calc_core::wheel::{FRAME_MS, Gesture, Side};
use calc_core::services::Services as _;
use calc_core::{Input, Key};
use calc_device::{SCAN_PERIOD_MS, pins, press_input, release_input};
#[cfg(not(feature = "board-frankenplisp"))]
use calc_device::WheelRecognizer;
#[cfg(not(any(feature = "board-pb1-two-wheels", feature = "board-frankenplisp")))]
use calc_device::Keypad;
use calc_fw_rp2350::tca8418::KeyEvent;
#[cfg(any(feature = "board-pb1-two-wheels", feature = "board-frankenplisp"))]
use calc_fw_rp2350::tca8418::KeyQueue;
#[cfg(feature = "board-pb1-two-wheels")]
use calc_fw_rp2350::tca8418::Tca8418;
use calc_fw_rp2350::sleep;
#[cfg(not(any(feature = "board-pb1", feature = "board-frankenplisp")))]
use calc_device::render_shell_status;
#[cfg(feature = "board-pb1")]
use calc_device::{DisplayCaps, render_shell_status_caps};
#[cfg(feature = "board-pb1")]
use calc_fw_rp2350::pb1;
#[cfg(feature = "board-pb1")]
use calc_fw_rp2350::st7565::St7565;
use calc_fw_rp2350::gestures::GestureQueue;
#[cfg(not(any(feature = "board-pb1-two-wheels", feature = "board-frankenplisp")))]
use calc_fw_rp2350::rowpin;
#[cfg(feature = "board-frankenplisp")]
use calc_fw_rp2350::frankenplisp::{self, FrankenScreen};
use core::cell::RefCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(feature = "board-frankenplisp"))]
use embassy_executor::InterruptExecutor;
use embassy_executor::Spawner;
use embassy_rp::flash::Flash;
#[cfg(not(feature = "board-frankenplisp"))]
use embassy_rp::gpio::{Input as GpioInput, Pull};
#[cfg(any(feature = "board-pb1", feature = "board-frankenplisp"))]
use embassy_rp::gpio::{Level, Output};
#[cfg(all(
    any(not(feature = "board-pb1"), feature = "board-pb1-two-wheels"),
    not(feature = "board-frankenplisp")
))]
use embassy_rp::i2c::{self, I2c};
#[cfg(not(feature = "board-frankenplisp"))]
use embassy_rp::interrupt;
#[cfg(not(feature = "board-frankenplisp"))]
use embassy_rp::interrupt::{InterruptExt, Priority};
use embassy_rp::uart::{self, Uart, UartTx};
use embassy_rp::watchdog::Watchdog;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_time::{Duration, Instant, Ticker};
use calc_core::mem::{HEAP_BUDGET, Metered};
#[cfg(not(feature = "demo-reel"))]
use embedded_alloc::LlffHeap as Heap;
// Constant-time: `LlffHeap` walks a list of free blocks, which took a quarter of Deepdive's time.
#[cfg(feature = "demo-reel")]
use embedded_alloc::TlsfHeap as Heap;
#[cfg(feature = "uart-keys")]
use embedded_hal_nb::serial::Read as _;
#[cfg(not(any(feature = "board-pb1-two-wheels", feature = "board-frankenplisp")))]
use fwsvc::CScan;
use fwsvc::{BUSY, CANCEL, FlashServices, LONG_PENDING, Shared};
#[cfg(not(any(feature = "board-pb1", feature = "board-frankenplisp")))]
use ssd1306::mode::BufferedGraphicsMode;
#[cfg(not(any(feature = "board-pb1", feature = "board-frankenplisp")))]
use ssd1306::prelude::*;
#[cfg(not(any(feature = "board-pb1", feature = "board-frankenplisp")))]
use ssd1306::{I2CDisplayInterface, Ssd1306};
// The PB1 and FRANKENPLISP builds have no SSD1306; the dependency stays (the default build needs it), so mark it
// used rather than warn (`cargo::unused_dependencies`).
#[cfg(any(feature = "board-pb1", feature = "board-frankenplisp"))]
use ssd1306 as _;

/// The frame buffer at the board's display size (CADR-0046: the profile states it).
#[cfg(not(any(feature = "board-pb1", feature = "board-frankenplisp")))]
type Fb = calc_fw_rp2350::framebuf::FrameBuf128x32;
#[cfg(feature = "board-pb1")]
type Fb = calc_fw_rp2350::framebuf::FrameBuf128x64;

/// The perfboard display: ST7565R on blocking SPI0, CS1B, A0 and /RES as GPIO outputs.
#[cfg(feature = "board-pb1")]
type Pb1Display = St7565<
    embassy_rp::spi::Spi<'static, embassy_rp::peripherals::SPI0, embassy_rp::spi::Blocking>,
    Output<'static>,
    Output<'static>,
    Output<'static>,
>;

/// The panel's display capabilities for the calculator layout (CADR-0048): from the board
/// profile through the one mapping, `calc_device::display_caps` (WS-PL-16,
/// `docs/design/capabilities.md` §7.1). For the NHD-C12864FA the pitch is 360 µm, so double
/// height.
#[cfg(feature = "board-pb1")]
fn pb1_caps() -> DisplayCaps {
    calc_device::display_caps(&pb1::PANEL)
}

/// SPI0 at `pb1::SPI_HZ`, mode 3 (SCL idles HIGH; the ST7565R samples SI on the rising edge,
/// datasheet p.8 and the p.10 example), the three outputs at their idle level before they are
/// enabled (CS1B HIGH, A0 LOW, /RES HIGH; `Output::new` writes the level first), then the init.
#[cfg(feature = "board-pb1")]
fn pb1_display(
    spi0: embassy_rp::Peri<'static, embassy_rp::peripherals::SPI0>,
    sck: embassy_rp::Peri<'static, embassy_rp::peripherals::PIN_2>,
    mosi: embassy_rp::Peri<'static, embassy_rp::peripherals::PIN_3>,
    dc: embassy_rp::Peri<'static, embassy_rp::peripherals::PIN_4>,
    cs: embassy_rp::Peri<'static, embassy_rp::peripherals::PIN_5>,
    rst: embassy_rp::Peri<'static, embassy_rp::peripherals::PIN_28>,
) -> Pb1Display {
    use embassy_rp::spi;
    let mut cfg = spi::Config::default();
    cfg.frequency = pb1::SPI_HZ;
    cfg.polarity = spi::Polarity::IdleHigh;
    cfg.phase = spi::Phase::CaptureOnSecondTransition;
    let bus = spi::Spi::new_blocking_txonly(spi0, sck, mosi, cfg);
    let cs = Output::new(cs, Level::High);
    let a0 = Output::new(dc, Level::Low);
    let rst = Output::new(rst, Level::High);
    let mut display = St7565::new(bus, cs, a0, rst, pb1::PANEL_CONFIG);
    display.init(&mut embassy_time::Delay).ok();
    display
}

/// The FRANKENPLISP screen: the Sharp panel on blocking SPI0, SCS and DISP as GPIO outputs.
#[cfg(all(feature = "board-frankenplisp", not(feature = "demo-reel")))]
type RpFrankenScreen = FrankenScreen<
    embassy_rp::spi::Spi<'static, embassy_rp::peripherals::SPI0, embassy_rp::spi::Blocking>,
    Output<'static>,
    Output<'static>,
>;
#[cfg(feature = "demo-reel")]
type RpFrankenScreen =
    FrankenScreen<panel_dma::PanelSpi, panel_dma::PanelScs, Output<'static>>;

/// A static that only thread mode may touch. No critical section: a screen write takes up to
/// 100 ms, and interrupts (the time driver `Delay` reads) must stay on through it.
#[cfg(feature = "board-frankenplisp")]
struct ThreadSlot<T>(RefCell<T>);

// SAFETY: single core, and `with` refuses every caller but thread mode, so there is never a second
// context that reaches the `RefCell` (which itself refuses re-entry).
#[cfg(feature = "board-frankenplisp")]
unsafe impl<T> Sync for ThreadSlot<T> {}

#[cfg(feature = "board-frankenplisp")]
impl<T> ThreadSlot<T> {
    fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        use cortex_m::peripheral::{SCB, scb::VectActive};
        assert!(SCB::vect_active() == VectActive::ThreadMode);
        f(&mut self.0.borrow_mut())
    }
}

/// The screen, from `install_sharp` on (about 18 KB).
#[cfg(feature = "board-frankenplisp")]
static SHARP: ThreadSlot<Option<RpFrankenScreen>> = ThreadSlot(RefCell::new(None));

#[cfg(feature = "board-frankenplisp")]
fn install_sharp(screen: RpFrankenScreen) {
    SHARP.with(|s| *s = Some(screen));
}

/// The VCOM duty (`FrankenScreen::keep_alive`), through `fwsvc::alive`. Nothing before
/// `install_sharp`.
#[cfg(feature = "board-frankenplisp")]
pub(crate) fn franken_keepalive() {
    #[cfg(feature = "demo-reel")]
    {
        let from = TICK_FROM.load(Ordering::Relaxed);
        let ms = (Instant::now().as_millis() as u32).wrapping_sub(from);
        assert!(from == 0 || ms < TICK_MAX_MS, "the reel is stuck");
    }
    SHARP.with(|s| {
        if let Some(screen) = s {
            screen
                .keep_alive(Instant::now().as_micros(), &mut PanelDelay)
                .ok();
            fwsvc::feed_watchdog();
        }
    });
}

/// The times of the app in play (`demo-reel`): sums and longest, microseconds.
#[cfg(feature = "demo-reel")]
#[derive(Clone, Copy, Default)]
struct ReelStats {
    from_ms: u64,
    ticks: u32,
    tick_us: u32,
    tick_max: u32,
    pictures: u32,
    lines: u32,
    /// Drawing the picture and doubling it for the panel; the picture may be one already shown.
    draws: u32,
    draw_us: u32,
}

#[cfg(feature = "demo-reel")]
static REEL_STATS: Mutex<CriticalSectionRawMutex, core::cell::Cell<ReelStats>> =
    Mutex::new(core::cell::Cell::new(ReelStats {
        from_ms: 0,
        ticks: 0,
        tick_us: 0,
        tick_max: 0,
        pictures: 0,
        lines: 0,
        draws: 0,
        draw_us: 0,
    }));

#[cfg(feature = "demo-reel")]
fn reel_stats(f: impl FnOnce(&mut ReelStats)) {
    REEL_STATS.lock(|c| {
        let mut s = c.get();
        f(&mut s);
        c.set(s);
    });
}

/// The settings the `b` command compares: fast flash reads, DMA to the screen.
#[cfg(feature = "demo-reel")]
const BENCH: [(bool, bool); 3] = [(false, false), (true, false), (true, true)];
#[cfg(feature = "demo-reel")]
const BENCH_APPS: [&str; 3] = ["plisp/flap", "plisp/snake", "plisp/paddle"];

/// The times of the app that just ended, one line; then all start again.
#[cfg(feature = "demo-reel")]
fn reel_report(tx: &mut UartTx<'_, uart::Blocking>, id: &str) {
    let s = REEL_STATS.lock(|c| c.get());
    let ms = (Instant::now().as_millis() - s.from_ms).max(1) as u32;
    let [send, wait] =
        [&panel_dma::SEND_US, &panel_dma::WAIT_US].map(|a| a.load(Ordering::Relaxed));
    let (sounds, render) = sound::stats();
    let fps10 = s.pictures * 10_000 / ms;
    let (t, d) = (s.ticks.max(1), s.draws.max(1));
    say(
        tx,
        &format!(
            "STATS {id}: {}.{} pictures/s ({} in {ms} ms, {} lines each), app {} us (max {}), draw {} us, \
             send {} us, wait {} us, heap peak {}, sounds {sounds}, longest render {render} us, fast flash {}, dma {}",
            fps10 / 10,
            fps10 % 10,
            s.pictures,
            s.lines / s.pictures.max(1),
            s.tick_us / t,
            s.tick_max,
            s.draw_us / d,
            send / d,
            wait / d,
            calc_core::mem::peak(),
            xip::regs()[0] & 0xff == 2,
            panel_dma::ON.load(Ordering::Relaxed),
        ),
    );
    reel_restart();
}

#[cfg(feature = "demo-reel")]
fn reel_restart() {
    calc_core::mem::reset_peak();
    reel_stats(|s| *s = ReelStats { from_ms: Instant::now().as_millis(), ..Default::default() });
    panel_dma::SEND_US.store(0, Ordering::Relaxed);
    panel_dma::WAIT_US.store(0, Ordering::Relaxed);
}

/// One frame of the demo reel, the host's commands, and the log lines of each app.
#[cfg(feature = "demo-reel")]
fn reel_tick(
    reel: &mut calc_fw_rp2350::reel::Reel,
    shell: &mut Shell,
    svc: &mut Shared<FlashServices>,
    tx: &mut UartTx<'_, uart::Blocking>,
    command: Option<u8>,
) {
    use calc_fw_rp2350::reel::Event;
    let was = shell.current_id();
    let from = Instant::now();
    #[cfg(feature = "profile")]
    profile::mark(profile::Part::App);
    TICK_FROM.store(from.as_millis() as u32, Ordering::Relaxed);
    let event = match command {
        Some(b'n') => Some(reel.skip()),
        Some(b'b') => {
            for _ in BENCH {
                reel.queue(&BENCH_APPS);
            }
            BENCH_AT.store(0, Ordering::Relaxed);
            Some(reel.skip())
        }
        // Each app twice: without the profiler, to see what it costs, then with it.
        #[cfg(feature = "profile")]
        Some(b'p') => {
            reel.queue(&PROFILE_APPS);
            reel.queue(&PROFILE_APPS);
            PROFILE_AT.store(0, Ordering::Relaxed);
            Some(reel.skip())
        }
        _ => reel.tick(shell, svc),
    };
    let us = from.elapsed().as_micros() as u32;
    while let Some(sound) = shell.take_app_sound() {
        sound::play(sound);
    }
    match event {
        Some(Event::Next(id)) => {
            #[cfg(feature = "profile")]
            profile::stop(was.0);
            reel_report(tx, was.0);
            say(tx, &format!("NEXT {}", id.0));
            fwsvc::STORE_US.store(0, Ordering::Relaxed);
        }
        Some(Event::Show(id)) => {
            let store = fwsvc::STORE_US.load(Ordering::Relaxed);
            say(tx, &format!("SHOW {} loaded in {us} us, {store} us of it in the store", id.0));
        }
        Some(Event::Play(id)) => {
            // The `b` command: the settings of this app. The load before it had the ones before.
            let at = BENCH_AT.load(Ordering::Relaxed);
            if at != usize::MAX {
                let last = (true, true);
                let (fast, dma) = BENCH.get(at / BENCH_APPS.len()).copied().unwrap_or(last);
                BENCH_AT.store(if at / BENCH_APPS.len() < BENCH.len() { at + 1 } else { usize::MAX }, Ordering::Relaxed);
                panel_dma::ON.store(dma, Ordering::Relaxed);
                if !xip::set(fast) {
                    say(tx, "!! fast flash refused");
                }
            }
            say(tx, &format!("PLAY {}", id.0));
            #[cfg(feature = "profile")]
            {
                calc_core::prof::clear();
                let at = PROFILE_AT.load(Ordering::Relaxed);
                if at < 2 * PROFILE_APPS.len() {
                    PROFILE_AT.store(at + 1, Ordering::Relaxed);
                    if at >= PROFILE_APPS.len() {
                        profile::start();
                    }
                }
            }
            reel_restart();
        }
        Some(Event::Skip(id)) => say(tx, &format!("!! SKIP {}", id.0)),
        None => reel_stats(|s| {
            s.ticks += 1;
            s.tick_us += us;
            s.tick_max = s.tick_max.max(us);
            // What the allocator adds to the meter's count. It walks every block, so not often.
            #[cfg(feature = "profile")]
            if s.ticks % 64 == 32 {
                let live = calc_core::mem::in_use();
                // Not `used()`: it borrows the heap twice and panics (embedded-alloc 0.7).
                say(tx, &format!("HEAP {live} counted, {} taken", HEAP_SIZE - HEAP.inner().free()));
            }
        }),
    }
}

/// The preference that says that this deck passed the key test.
#[cfg(feature = "demo-reel")]
const PREF_DECK_OK: &str = "deck_ok";

/// Once a frame: what the keys did, for the key test and the log, and whose turn it is.
#[cfg(feature = "demo-reel")]
fn front_tick(
    front: &mut calc_fw_rp2350::front::Front,
    reel: &mut calc_fw_rp2350::reel::Reel,
    shell: &Shell,
    svc: &mut Shared<FlashServices>,
    tx: &mut UartTx<'_, uart::Blocking>,
) {
    use calc_fw_rp2350::deck::{CONTACTS, touching};
    use calc_fw_rp2350::front::Mode;
    use calc_fw_rp2350::keytest::describe;
    let now_ms = Instant::now().as_millis();
    let was = front.mode;
    let (now, closed) = keys::test::take();
    let new = front.contacts(now_ms, now, closed);
    // A game played by hand needs its time, so nothing is written then.
    if front.mode != Mode::Hand {
        for contact in (0..CONTACTS).filter(|n| new >> n & 1 != 0) {
            let mut line = String::from("KEY ");
            describe(contact, &mut line).ok();
            say(tx, &line);
        }
    }
    if let Some((idle, low)) = keys::test::wires() {
        let mut found = Vec::new();
        touching(idle, &low, |t| found.push(t));
        if front.wires(now_ms, found.into_iter()) {
            for n in 0..front.test.problems() {
                let mut line = String::from("WIRES ");
                front.test.problem(n, &mut line).ok();
                say(tx, &line);
            }
        }
    }
    if front.mode == Mode::Test && !front.tested && front.test.passed() {
        front.tested = true;
        let by_host = keys::test::BY_HOST.load(Ordering::Relaxed);
        if !by_host {
            svc.pref_set(PREF_DECK_OK, 1);
        }
        say(tx, if by_host { "KEYS all work, some of them pressed by the host" } else { "KEYS all work" });
    }
    if front.frame(now_ms, shell.is_off()) {
        reel.skip();
    }
    if front.tested || front.mode == Mode::Hand {
        reel.leave_calculator();
    }
    if front.mode != was {
        say(tx, &format!("MODE {:?}, {} keys have worked", front.mode, front.test.count()));
    }
}

/// Draws the key test.
#[cfg(feature = "demo-reel")]
fn render_test(test: &calc_fw_rp2350::keytest::KeyTest) {
    SHARP.with(|s| {
        if let Some(screen) = s {
            let draw = |f: &mut _| {
                test.draw(f).ok();
            };
            screen.render(draw, || Instant::now().as_micros(), &mut PanelDelay).ok();
        }
    });
    fwsvc::feed_watchdog();
}

/// What the panel shows, for the host's `s` command.
#[cfg(feature = "demo-reel")]
fn log_screen() {
    let mut hex = String::with_capacity(6_100);
    SHARP.with(|s| {
        if let Some(s) = s {
            for p in 0..15 {
                for b in s.shown().page(p) {
                    hex.push(char::from_digit(u32::from(b >> 4), 16).unwrap());
                    hex.push(char::from_digit(u32::from(b & 15), 16).unwrap());
                }
            }
        }
    });
    usb::log(&format!("SCREEN {hex}"));
}

/// When the last tick of the reel started (ms), and how long one may take: a load that never ends
/// feeds the watchdog, so `franken_keepalive` ends it with a panic, and the demo starts again.
#[cfg(feature = "demo-reel")]
pub(crate) static TICK_FROM: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
#[cfg(feature = "demo-reel")]
const TICK_MAX_MS: u32 = 30_000;

/// The apps of the `p` command, and how far it is.
#[cfg(feature = "profile")]
const PROFILE_APPS: [&str; 8] = [
    "plisp/flap", "plisp/paddle", "plisp/slipstream", "plisp/deepdive", "plisp/flameball", "plisp/runner", "plisp/snake",
    "plisp/steps",
];
#[cfg(feature = "profile")]
static PROFILE_AT: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(usize::MAX);

/// The next app of the `b` command, or `MAX`.
#[cfg(feature = "demo-reel")]
static BENCH_AT: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(usize::MAX);

/// Draws the shell on the Sharp panel; true when lines were sent.
#[cfg(feature = "board-frankenplisp")]
fn render_sharp(shell: &Shell) -> bool {
    #[cfg(feature = "demo-reel")]
    let from = (Instant::now(), not_drawing_us());
    let view = shell.view();
    let status = shell.status();
    let sent = SHARP.with(|s| {
        s.as_mut().map_or(0, |screen| {
            screen
                .render_shell(&view, &status, || Instant::now().as_micros(), &mut PanelDelay)
                .unwrap_or(0)
        })
    });
    fwsvc::feed_watchdog();
    #[cfg(feature = "demo-reel")]
    reel_stats(|s| {
        let us = from.0.elapsed().as_micros() as u32;
        s.draws += 1;
        s.draw_us += us.saturating_sub(not_drawing_us().wrapping_sub(from.1));
        s.pictures += u32::from(sent > 0);
        s.lines += sent as u32;
    });
    sent > 0
}

#[cfg(all(feature = "board-frankenplisp", not(feature = "demo-reel")))]
use embassy_time::Delay as PanelDelay;
#[cfg(feature = "demo-reel")]
use panel_dma::CountedDelay as PanelDelay;

/// The time spent sending to the panel and waiting for it, so far.
#[cfg(feature = "demo-reel")]
fn not_drawing_us() -> u32 {
    panel_dma::SEND_US.load(Ordering::Relaxed).wrapping_add(panel_dma::WAIT_US.load(Ordering::Relaxed))
}

#[global_allocator]
static HEAP: Metered<Heap> = Metered::new(Heap::empty());

/// Physical heap = the meter's budget (docs/CONTRACTS.md §18.3).
#[cfg(not(feature = "demo-reel"))]
const HEAP_SIZE: usize = HEAP_BUDGET;
/// `TlsfHeap` puts 8 bytes in front of each block and rounds it to 16, which the meter does not
/// count: this much more, so that the meter still refuses first for blocks of 60 bytes or so.
#[cfg(feature = "demo-reel")]
const HEAP_SIZE: usize = HEAP_BUDGET + 40 * 1024;

// The pin table (`calc_device::pins`) is the single source of truth. embassy-rp names pins by
// type (`p.PIN_6`), so the literals below are what this file actually passes; the asserts make a
// change to the table (or to a literal) a compile error rather than a silent miswiring.
const FW_UART_TX: u8 = 0;
const FW_UART_RX: u8 = 1;
const FW_ROWS: [u8; 5] = [6, 7, 8, 9, 10];
const FW_COLS: [u8; 6] = [11, 12, 13, 14, 15, 16];
const FW_ENC: [u8; 3] = [17, 18, 19];
/// The two-wheel handheld: the key chip's SDA, SCL, INT, RESET, then the left wheel's A, B, switch.
#[cfg(feature = "board-pb1-two-wheels")]
const _: () = {
    use calc_fw_rp2350::board::{Keys, PB1_TWO_WHEELS as B};
    let Keys::Tca8418 { sda: 6, scl: 7, int: 8, reset: 9 } = B.keys else { panic!() };
    let Some(l) = B.left else { panic!() };
    assert!(l.a == 10 && l.b == 11 && l.sw == 12);
    assert!(B.right.a == 17 && B.right.b == 18 && B.right.sw == 19);
};
const FW_I2C_SDA: u8 = 4;
const FW_I2C_SCL: u8 = 5;
const FW_I2C_ADDR: u8 = 0x3C; // `I2CDisplayInterface::new` uses 0x3C.
const _: () = {
    assert!(pins::UART_TX == FW_UART_TX);
    assert!(pins::UART_RX == FW_UART_RX);
    let mut i = 0;
    while i < FW_ROWS.len() {
        assert!(pins::ROW_PINS[i] == FW_ROWS[i]);
        i += 1;
    }
    let mut i = 0;
    while i < FW_COLS.len() {
        assert!(pins::COL_PINS[i] == FW_COLS[i]);
        i += 1;
    }
    assert!(pins::ENC_A == FW_ENC[0]);
    assert!(pins::ENC_B == FW_ENC[1]);
    assert!(pins::ENC_SW == FW_ENC[2]);
    assert!(pins::I2C_SDA == FW_I2C_SDA);
    assert!(pins::I2C_SCL == FW_I2C_SCL);
    assert!(pins::I2C_ADDR == FW_I2C_ADDR);
};

/// Gestures from the 1 ms recognizer task to the main loop. While `main` is busy (a long
/// evaluation) the queue coalesces turns and never loses a press, long press or release; see
/// `calc_fw_rp2350::gestures`. A `LongPress` in it raises `LONG_PENDING`, which cancels a running
/// evaluation (A4).
static GQ: Mutex<CriticalSectionRawMutex, RefCell<GestureQueue>> =
    Mutex::new(RefCell::new(GestureQueue::new()));

/// The shell around the Clojure Calculator (CLC1-T9, ASK-0138 A): unloaded while another app is in
/// front and made again on return (CADR-0117 decision 4). Its first start brings the Rust one's
/// history over (`calc_app::bring_over`).
fn clojure_shell(svc: &Shared<FlashServices>) -> Shell {
    use calc_core::eval_service::Evaluator;
    // Every app's step budget feeds the watchdog, its load included (WS-PL, PR 563).
    calc_core::clojure_app::set_keepalive(Some(fwsvc::alive));
    let (c, b, mut s) = (svc.clone(), svc.clone(), svc.clone());
    let cancel = move || c.clone().cancel_requested();
    let busy = move || b.clone().busy();
    calc_device::calc_app::bring_over(&mut s);
    let make = calc_device::calc_app::make;
    let mut shell = Shell::with_calculator(make());
    shell.set_evaluator(
        Evaluator::new(calc_core::Gc::new(cancel), calc_core::Gc::new(busy)),
        &mut s,
    );
    shell.set_calculator_factory(make);
    shell.start_calculator(&mut s);
    shell
}

/// The foreground app wants double click (`Shell::uses_double_click`); the task hands it to the
/// recognizer. Written by `main` after every shell call, read by the task every millisecond.
static USES_DCLICK: AtomicBool = AtomicBool::new(true);

/// Runs above the thread-mode executor, so the blocking ~12 ms display flush cannot starve it.
#[cfg(not(feature = "board-frankenplisp"))]
static HIGH: InterruptExecutor = InterruptExecutor::new();

#[cfg(not(feature = "board-frankenplisp"))]
#[interrupt]
unsafe fn SWI_IRQ_1() {
    unsafe { HIGH.on_interrupt() }
}

/// One wheel: its pins and its recognizer.
#[cfg(not(feature = "board-frankenplisp"))]
struct WheelIn {
    side: Side,
    a: GpioInput<'static>,
    b: GpioInput<'static>,
    sw: GpioInput<'static>,
    /// Exchange A and B (the wheel's direction, from the board profile).
    swap: bool,
    rec: WheelRecognizer,
}

#[cfg(not(feature = "board-frankenplisp"))]
impl WheelIn {
    fn new(
        side: Side,
        [a, b, sw]: [GpioInput<'static>; 3],
        pins: calc_fw_rp2350::board::WheelPins,
    ) -> Self {
        let swap = pins.swap.unwrap_or(false);
        WheelIn { side, a, b, sw, swap, rec: WheelRecognizer::new(true) }
    }

    /// One 1 ms sample; `frame`: also send what was turned in this frame.
    fn sample(&mut self, now: u64, frame: bool) {
        let (mut a, mut b) = (self.a.is_high(), self.b.is_high());
        if self.swap {
            core::mem::swap(&mut a, &mut b);
        }
        let gestures = self.rec.step(now, a, b, self.sw.is_low());
        let turn = if frame { self.rec.end_frame() } else { None };
        if gestures.is_empty() && turn.is_none() {
            return;
        }
        GQ.lock(|q| {
            let mut q = q.borrow_mut();
            for g in gestures.into_iter().chain(turn) {
                if g == Gesture::LongPress {
                    LONG_PENDING.store(true, Ordering::Release);
                }
                q.push(self.side, g);
            }
        });
    }
}

/// Samples the wheels every 1 ms, left first (CADR-0106 decision 4), into their recognizers (which
/// debounce the switch over 5 ms and decode full detents; fast spins skip states at 5 ms). Also
/// watches the keys: C while an evaluation runs cancels it (`KeySource`). Allocation here is the
/// recognizers' small `Vec`s only; the heap's critical section makes that safe from an interrupt.
#[cfg(not(feature = "board-frankenplisp"))]
#[embassy_executor::task]
async fn wheel_task(mut left: Option<WheelIn>, mut right: WheelIn, mut keys: KeySource) {
    let mut dclick = true;
    let mut ticker = Ticker::every(Duration::from_millis(1));
    let mut next_frame = 0u64;
    loop {
        ticker.next().await;
        let now = Instant::now().as_millis();
        let want = USES_DCLICK.load(Ordering::Acquire);
        let frame = now >= next_frame;
        if frame {
            next_frame = now + FRAME_MS;
        }
        for w in left.iter_mut().chain([&mut right]) {
            if want != dclick {
                w.rec.set_uses_double_click(want);
            }
            w.sample(now, frame);
        }
        dclick = want;
        keys.poll();
    }
}

/// What watches the keys from the 1 ms task: on a matrix board the C key alone, while an evaluation
/// runs (`CScan`); C, or SHIFT then C, cancels it (the physical key, not the SHIFT latch).
#[cfg(not(any(feature = "board-pb1-two-wheels", feature = "board-frankenplisp")))]
type KeySource = CScan;

/// On the two-wheel handheld: the key chip, all the time. Its events go to `KEYS`.
#[cfg(feature = "board-pb1-two-wheels")]
struct KeySource {
    chip: Tca8418<I2c<'static, embassy_rp::peripherals::I2C1, i2c::Blocking>>,
    int: GpioInput<'static>,
    /// Open drain: the breakout has a 10 k pull-up and a diode, so it is only ever driven LOW.
    reset: embassy_rp::gpio::Flex<'static>,
    /// What to do when the chip does not answer: 1 ms ticks until the next step.
    down: Option<u16>,
    /// RESET is to go LOW on the next tick.
    pulse: bool,
}

/// Key events from the chip (or the hand-wired deck, `keys`) to the main loop. 32 is three full chip queues.
#[cfg(any(feature = "board-pb1-two-wheels", feature = "board-frankenplisp"))]
static KEYS: Mutex<CriticalSectionRawMutex, RefCell<KeyQueue>> =
    Mutex::new(RefCell::new(KeyQueue::new()));

#[cfg(feature = "board-pb1-two-wheels")]
impl KeySource {
    /// Ticks from a failure to the next try, and at boot. RESET is LOW for one of them (1 ms; the
    /// chip needs 120 us).
    const RETRY_TICKS: u16 = 500;
    const BOOT_TICKS: u16 = 5;

    fn poll(&mut self) {
        let mut each = |e: KeyEvent| {
            if e == KeyEvent::Down(Key::C) && BUSY.load(Ordering::Acquire) {
                CANCEL.store(true, Ordering::Release);
            }
            KEYS.lock(|q| q.borrow_mut().push(e));
        };
        let r = match &mut self.down {
            Some(0) => {
                self.down = None;
                self.chip.init(&mut each)
            }
            Some(n) => {
                if core::mem::take(&mut self.pulse) {
                    self.reset.set_low();
                    self.reset.set_as_output();
                } else {
                    self.reset.set_as_input();
                }
                *n -= 1;
                return;
            }
            None if self.int.is_low() => self.chip.poll(&mut each),
            None => return,
        };
        if r.is_err() {
            self.down = Some(Self::RETRY_TICKS);
            self.pulse = true;
        }
    }
}

/// One UART line. Fed in 32-byte chunks: a 4 KB echo line takes ~0.35 s at 115200 baud, and the
/// watchdog must not run out while it is written.
fn say(tx: &mut UartTx<'_, uart::Blocking>, line: &str) {
    for chunk in line.as_bytes().chunks(32) {
        fwsvc::alive();
        tx.blocking_write(chunk).ok();
    }
    tx.blocking_write(b"\r\n").ok();
    #[cfg(feature = "demo-reel")]
    usb::log(line);
}

/// What the main loop hands the shell.
enum Ev {
    In(Input),
    G(Side, Gesture),
}

#[cfg(not(feature = "panel-test"))]
#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    {
        // Aligned: `TlsfHeap::free` reads the blocks from the first byte on, and fails otherwise.
        #[repr(C, align(32))]
        struct Memory([MaybeUninit<u8>; HEAP_SIZE]);
        static mut HEAP_MEM: Memory = Memory([MaybeUninit::uninit(); HEAP_SIZE]);
        // Through `inner()`, never through the meter (§18.3).
        unsafe { HEAP.inner().init(&raw mut HEAP_MEM as usize, HEAP_SIZE) }
    }
    // MSPLIM, CCR.STKOFHFNMIGN, fault enables and the MPU guard. A broken layout is a build
    // problem, not a runtime one: this assert is the first thing a hardware run shows.
    assert!(crash::layout_ok());
    crash::arm();

    let p = embassy_rp::init(Default::default());

    // The demo image: a crash or a hang restarts it, and after three such starts in a row the fourth
    // starts USB and nothing else, so the 1200-baud touch can bring a new image. It does not go to
    // the ROM loader itself: on the board (2026-12-23) that start was never seen on USB again.
    #[cfg(feature = "demo-reel")]
    {
        let starts = crash::count_start();
        usb::start(p.USB);
        if starts >= 3 {
            let (line, file) = crash::panic_at();
            let (kind, file) = (crash::take(), String::from_utf8_lossy(&file));
            loop {
                usb::log(&format!("SAFE after {starts} crashes, the last {kind:?}, panic at {file}:{line}"));
                embassy_time::Timer::after_secs(5).await;
            }
        }
        // A flash that cannot be read stops everything, USB too: only the watchdog ends that, and
        // the count above then keeps the image to USB. The 1 s watchdog replaces this one below.
        // SAFETY: the second `Watchdog` below takes over; both run on this thread.
        let mut wd = Watchdog::new(unsafe { embassy_rp::peripherals::WATCHDOG::steal() });
        wd.start(Duration::from_secs(5));
        fwsvc::fix_watchdog_reset_mask();
        let slow = xip::regs();
        let ok = xip::set(true);
        usb::log(&format!("FLASH {slow:x?}, now {:x?}, fast {ok}", xip::regs()));
    }

    // Boot-time check, before the pins are consumed: the peripheral each `p.PIN_n` below really
    // is GP`n`, so a changed literal below is caught as well as a changed table (the const
    // asserts above tie `FW_*` to `calc_device::pins`; this ties the literals to `FW_*`).
    #[cfg(not(feature = "board-frankenplisp"))]
    {
        use embassy_rp::gpio::Pin;
        let rows = [
            p.PIN_6.pin(),
            p.PIN_7.pin(),
            p.PIN_8.pin(),
            p.PIN_9.pin(),
            p.PIN_10.pin(),
        ];
        let cols = [
            p.PIN_11.pin(),
            p.PIN_12.pin(),
            p.PIN_13.pin(),
            p.PIN_14.pin(),
            p.PIN_15.pin(),
            p.PIN_16.pin(),
        ];
        let enc = [p.PIN_17.pin(), p.PIN_18.pin(), p.PIN_19.pin()];
        assert!(rows == FW_ROWS && cols == FW_COLS && enc == FW_ENC);
        assert!(p.PIN_0.pin() == FW_UART_TX && p.PIN_1.pin() == FW_UART_RX);
        #[cfg(not(feature = "board-pb1"))]
        assert!(p.PIN_4.pin() == FW_I2C_SDA && p.PIN_5.pin() == FW_I2C_SCL);
        #[cfg(feature = "board-pb1")]
        assert!(
            [p.PIN_2.pin(), p.PIN_3.pin(), p.PIN_4.pin(), p.PIN_5.pin(), p.PIN_28.pin()]
                == pb1::DISPLAY_PINS
        );
    }

    // The same check for FRANKENPLISP, against `frankenplisp::*` (tied to the board profile there).
    #[cfg(feature = "board-frankenplisp")]
    {
        use embassy_rp::gpio::Pin;
        use frankenplisp::{SHARP_DISP, SHARP_SCLK, SHARP_SCS, SHARP_SI, UART_RX, UART_TX};
        assert!(p.PIN_28.pin() == UART_TX && p.PIN_29.pin() == UART_RX);
        assert!(p.PIN_22.pin() == SHARP_SCLK && p.PIN_23.pin() == SHARP_SI);
        assert!(p.PIN_21.pin() == SHARP_SCS && p.PIN_9.pin() == SHARP_DISP);
        assert!(p.PIN_11.pin() == frankenplisp::AMP_SD);
    }

    // The amp starts in shutdown, and stays there without `demo-reel`: no sound in that build. A
    // named binding, so the output lives as long as `main`; GP12 to GP14 are then not touched.
    #[cfg(feature = "board-frankenplisp")]
    let _amp_sd = Output::new(p.PIN_11, Level::Low);

    // Serial.
    let mut ucfg = uart::Config::default();
    ucfg.baudrate = 115_200;
    #[cfg_attr(not(feature = "uart-keys"), allow(unused_variables, unused_mut))]
    #[cfg(not(feature = "board-frankenplisp"))]
    let (mut tx, mut rx) = Uart::new_blocking(p.UART0, p.PIN_0, p.PIN_1, ucfg).split();
    #[cfg(feature = "board-frankenplisp")]
    #[cfg_attr(not(feature = "uart-keys"), allow(unused_variables, unused_mut))]
    let (mut tx, mut rx) = Uart::new_blocking(p.UART0, p.PIN_28, p.PIN_29, ucfg).split();

    // Every busy-wait cycle count assumes this clock (`rowpin::SYS_CLK_HZ`: the key-row pulse,
    // the cancel scan's settle). The check runs here, once the UART is up and before the keys
    // are set up, so a clock change prints one line before it stops, instead of a silent reset
    // loop (the panic resets the chip through the watchdog and the line comes again each boot).
    let clk = embassy_rp::clocks::clk_sys_freq();
    if clk != calc_fw_rp2350::rowpin::SYS_CLK_HZ {
        say(
            &mut tx,
            &format!("!! clk_sys {clk} != {}", calc_fw_rp2350::rowpin::SYS_CLK_HZ),
        );
        // `say` only queues the bytes: wait until the last bit is out before the panic resets.
        tx.blocking_flush().ok();
        while tx.busy() {}
        panic!("clk_sys {clk} Hz, expected {}", calc_fw_rp2350::rowpin::SYS_CLK_HZ);
    }

    // Keypad matrix. (FRANKENPLISP: `keys`, below.)
    #[cfg(not(any(feature = "board-pb1-two-wheels", feature = "board-frankenplisp")))]
    let (mut keypad, keys, left) = {
    // Pins per calc_device::pins (rows GP6-GP10, cols GP11-GP16, encoder A/B/SW GP17-GP19).
    // Rows start released (inputs with pull-up), never `Output … Level::High`: the matrix has no
    // diodes, so no row may drive HIGH while another drives LOW (WS-FW-4, `rowpin`).
    let rows = [
        rowpin::row(p.PIN_6),
        rowpin::row(p.PIN_7),
        rowpin::row(p.PIN_8),
        rowpin::row(p.PIN_9),
        rowpin::row(p.PIN_10),
    ];
    let cols = [
        GpioInput::new(p.PIN_11, Pull::Up),
        GpioInput::new(p.PIN_12, Pull::Up),
        GpioInput::new(p.PIN_13, Pull::Up),
        GpioInput::new(p.PIN_14, Pull::Up),
        GpioInput::new(p.PIN_15, Pull::Up),
        GpioInput::new(p.PIN_16, Pull::Up),
    ];
    (Keypad::new(rows, cols), CScan::new(), None)
    };
    // The two-wheel handheld: the key chip on I2C1, the left wheel (pins checked above).
    #[cfg(feature = "board-pb1-two-wheels")]
    let (keys, left) = {
        let mut icfg = i2c::Config::default();
        icfg.frequency = 400_000;
        let mut reset = embassy_rp::gpio::Flex::new(p.PIN_9);
        reset.set_as_input();
        let keys = KeySource {
            chip: Tca8418::new(I2c::new_blocking(p.I2C1, p.PIN_7, p.PIN_6, icfg)),
            int: GpioInput::new(p.PIN_8, Pull::Up),
            reset,
            // A reset first: the chip keeps its state when only the MCU restarts.
            down: Some(KeySource::BOOT_TICKS),
            pulse: true,
        };
        let pins = calc_fw_rp2350::board::PB1_TWO_WHEELS.left.unwrap();
        let left = [
            GpioInput::new(p.PIN_10, Pull::Up),
            GpioInput::new(p.PIN_11, Pull::Up),
            GpioInput::new(p.PIN_12, Pull::Up),
        ];
        (keys, Some(WheelIn::new(Side::Left, left, pins)))
    };
    #[cfg(not(feature = "board-frankenplisp"))]
    interrupt::SWI_IRQ_1.set_priority(Priority::P2);
    #[cfg(not(feature = "board-frankenplisp"))]
    HIGH.start(interrupt::SWI_IRQ_1).spawn(
        wheel_task(
            left,
            WheelIn::new(
                Side::Right,
                [
                    GpioInput::new(p.PIN_17, Pull::Up),
                    GpioInput::new(p.PIN_18, Pull::Up),
                    GpioInput::new(p.PIN_19, Pull::Up),
                ],
                calc_fw_rp2350::board::PB1.right,
            ),
            keys,
        )
        .unwrap(),
    );

    // Saved state and preferences: the last 1 MB of flash (memory.x STORE).
    fwsvc::check_store_region();
    let flash: fwsvc::RpFlash = Flash::new_blocking(p.FLASH);

    // Watchdog: ~1 s, paused while a debugger halts the core. Fed by the loop below, by `say`,
    // by the store at each flash operation and by `cancel_requested` during long evaluations.
    // Boot-loop guard first: three watchdog resets in a row mean the saved state (or what the
    // device does with it) is killing it, so boot without that state.
    let boots = {
        let mut wd = Watchdog::new(p.WATCHDOG);
        let boots = fwsvc::count_watchdog_boot(&mut wd);
        wd.pause_on_debug(true);
        wd.start(fwsvc::WATCHDOG_TIMEOUT);
        // embassy-rp wrote the RP2040 reset mask: replace it with the RP2350 one.
        fwsvc::fix_watchdog_reset_mask();
        boots
    };
    let skip_state = boots >= fwsvc::MAX_WATCHDOG_BOOTS;
    let mut healthy_cleared = boots == 0;

    // Display: blocking I2C0, SSD1306 128x32 at 0x3C.
    #[cfg(not(any(feature = "board-pb1", feature = "board-frankenplisp")))]
    let mut display = {
        let mut icfg = i2c::Config::default();
        icfg.frequency = 400_000;
        let i2c = I2c::new_blocking(p.I2C0, p.PIN_5, p.PIN_4, icfg);
        let interface = I2CDisplayInterface::new(i2c);
        let mut display: Ssd1306<_, _, BufferedGraphicsMode<DisplaySize128x32>> =
            Ssd1306::new(interface, DisplaySize128x32, DisplayRotation::Rotate0)
                .into_buffered_graphics_mode();
        display.init().ok();
        display
    };
    // Display (board-pb1): the ST7565R panel on SPI0, 128x64.
    #[cfg(feature = "board-pb1")]
    let mut display = pb1_display(p.SPI0, p.PIN_2, p.PIN_3, p.PIN_4, p.PIN_5, p.PIN_28);

    // Display (board-frankenplisp): the Sharp panel on SPI0 (mode 0), SCS and DISP low first. It
    // is installed before the store opens, so `fwsvc::alive` keeps VCOM moving from the first
    // flash call. No data write follows the clear until `render_sharp` sends the first screen.
    #[cfg(feature = "board-frankenplisp")]
    {
        #[cfg(not(feature = "demo-reel"))]
        use embassy_rp::spi;
        // The demo image drives the panel at its limit: a full picture takes half the time.
        const HZ: u32 = if cfg!(feature = "demo-reel") {
            calc_fw_rp2350::ls027::SPI_MAX_HZ
        } else {
            frankenplisp::SPI_HZ
        };
        #[cfg(feature = "demo-reel")]
        let bus = panel_dma::PanelSpi::new(p.PIO1, p.PIN_22, p.PIN_23, HZ);
        #[cfg(not(feature = "demo-reel"))]
        let bus = {
            let mut cfg = spi::Config::default();
            cfg.frequency = HZ;
            cfg.polarity = spi::Polarity::IdleLow;
            cfg.phase = spi::Phase::CaptureOnFirstTransition;
            spi::Spi::new_blocking_txonly(p.SPI0, p.PIN_22, p.PIN_23, cfg)
        };
        let scs = Output::new(p.PIN_21, Level::Low);
        let disp = Output::new(p.PIN_9, Level::Low);
        #[cfg(feature = "demo-reel")]
        let scs = panel_dma::PanelScs(scs);
        let mut screen = FrankenScreen::new(bus, scs, disp, HZ);
        fwsvc::feed_watchdog();
        let on = screen.power_on(Instant::now().as_micros(), &mut PanelDelay);
        fwsvc::feed_watchdog();
        install_sharp(screen);
        if on.is_err() {
            say(&mut tx, "!! screen power-on failed");
        }
    }

    // FW-1 power pulls (PPL1-T2): the save-storm test build runs its own loop from here and never
    // comes back (see `savestorm_run` for why it has a return type).
    #[cfg(all(
        feature = "fw1-savestorm",
        not(any(feature = "board-pb1", feature = "board-frankenplisp"))
    ))]
    let flash = savestorm_run(&mut tx, flash, skip_state, healthy_cleared, &mut display).await;
    #[cfg(all(feature = "fw1-savestorm", feature = "board-pb1"))]
    let flash = {
        let mut counter = Pb1Counter { display: &mut display, fb: Fb::default() };
        savestorm_run(&mut tx, flash, skip_state, healthy_cleared, &mut counter).await
    };

    // One `Services` for the shell, its evaluator and the apps (§15.9 rule 9): the Clojure
    // Calculator saves through `store_commit`, the shell reads preferences and device info.
    let services = FlashServices::new(flash, skip_state);
    // The owner pads (CADR-0137): GPIO 35 to 43 exist on the RP2350B only. The two-wheel handheld
    // has its key chip on I2C1, the pads' bus, so it gets no pads.
    // FRANKENPLISP starts no pads.
    #[cfg(all(
        feature = "rp235xb",
        not(feature = "board-pb1-two-wheels"),
        not(feature = "board-frankenplisp")
    ))]
    let services = services.with_pads(calc_fw_rp2350::io_hw::Pads::new(
        calc_fw_rp2350::io_hw::PadPeris {
            i2c: p.I2C1,
            sda: p.PIN_38,
            scl: p.PIN_39,
            adc: p.ADC,
            pio: p.PIO2,
            pwm9: p.PWM_SLICE9,
            pwm10: p.PWM_SLICE10,
            p35: p.PIN_35,
            p36: p.PIN_36,
            p37: p.PIN_37,
            p42: p.PIN_42,
            p43: p.PIN_43,
        },
    ));
    let mut svc = Shared::new(services);
    let mut shell = clojure_shell(&svc);
    #[cfg(feature = "demo-reel")]
    let mut reel = {
        sound::start(p.PIO0, p.DMA_CH0, p.PIN_12, p.PIN_13, p.PIN_14, _amp_sd);
        let seed = u32::from_le_bytes(core::array::from_fn(|_| embassy_rp::clocks::RoscRng::next_u8()));
        calc_fw_rp2350::reel::Reel::new(&mut shell, seed)
    };
    #[cfg(feature = "demo-reel")]
    let mut front = {
        let tested = svc.pref_get(PREF_DECK_OK) == Some(1);
        say(&mut tx, if tested { "DECK passed the key test" } else { "DECK not tested yet" });
        calc_fw_rp2350::front::Front::new(tested)
    };
    #[cfg(feature = "board-frankenplisp")]
    keys::start(keys::Pins {
        rows: (p.PIN_0, p.PIN_1, p.PIN_2, p.PIN_3, p.PIN_4),
        cols: (p.PIN_5, p.PIN_6, p.PIN_7, p.PIN_8, p.PIN_10, p.PIN_15),
        c: p.PIN_16,
        up: p.PIN_17,
        enter: p.PIN_18,
        down: p.PIN_19,
    });
    // BOOT ANIMATION (§16.3): every reset is a cold power-on, so the shell's boot trigger is
    // called here, once, before the first render; the 20-frame animation then runs from the
    // `shell.tick` below (the first key or gesture ends it and is delivered). `power()` is
    // `None` on this board, so no power animation can start and no battery glyph shows.
    // The picture is picked by the ring oscillator (CADR-0108); `Services` is not involved.
    // The demo reel opens with picture 0, the p'lisp word.
    shell.set_boot_art(if cfg!(feature = "demo-reel") { 0 } else { embassy_rp::clocks::RoscRng::next_u8() });
    shell.boot(&mut svc);
    USES_DCLICK.store(shell.uses_double_click(), Ordering::Release);

    // `shown` is what the panel shows; `fb` is the next picture. Flush only when they differ.
    // (FRANKENPLISP keeps its frames in `FrankenScreen`.)
    #[cfg(not(feature = "board-frankenplisp"))]
    let mut fb = Fb::default();
    #[cfg(not(feature = "board-frankenplisp"))]
    let mut shown = Fb::default();
    #[cfg(feature = "board-frankenplisp")]
    render_sharp(&shell);
    #[cfg(not(any(feature = "board-pb1", feature = "board-frankenplisp")))]
    {
        render_shell_status(&shell.view(), &shell.status(), &mut fb).ok();
        render_shell_status(&shell.view(), &shell.status(), &mut display).ok();
        display.flush().ok();
    }
    #[cfg(feature = "board-pb1")]
    {
        render_shell_status_caps(&shell.view(), &shell.status(), pb1_caps(), &mut fb).ok();
        display.flush(&fb).ok();
    }
    #[cfg(not(feature = "board-frankenplisp"))]
    shown.clone_from(&fb);

    say(&mut tx, "BOOT");
    #[cfg(feature = "board-pb1-two-wheels")]
    if calc_fw_rp2350::board::PB1_TWO_WHEELS.left.unwrap().swap.is_none() {
        say(&mut tx, "!! left wheel direction not set in the board profile");
    }
    // §18.7: once after BOOT, if the previous run ended in a crash; the note is cleared.
    if let Some(kind) = crash::take() {
        say(&mut tx, &format!("CRASH {kind}"));
        #[cfg(feature = "demo-reel")]
        if kind == "panic" {
            let (line, file) = crash::panic_at();
            say(&mut tx, &format!("AT {}:{line}", String::from_utf8_lossy(&file)));
        }
    }
    if skip_state {
        say(
            &mut tx,
            "!! 3 watchdog resets in a row: starting without the saved state",
        );
    }
    let mut save_errors_seen = 0u32;
    // C press that cancelled an evaluation: its key event is swallowed until this time (ms).
    let mut swallow_c_until: Option<u64> = None;
    // For the `MENU` / `APP` lines (§8).
    let mut last_menu = shell.menu_open();
    let mut last_app = shell.current_id();
    #[cfg(feature = "demo-reel")]
    let mut sound_was = calc_fw_rp2350::mute::sound_on(&mut svc);

    // The panel is lit; auto-off (the editor's `off` state) turns it off until any key.
    // (FRANKENPLISP: a blank picture.)
    #[cfg_attr(feature = "board-frankenplisp", allow(unused_mut))]
    let mut lit = true;
    let mut sleep_gate = sleep::SleepGate::default();
    let mut last_tick = Instant::now().as_millis();
    let mut ticker = Ticker::every(Duration::from_millis(SCAN_PERIOD_MS as u64));
    loop {
        ticker.next().await;
        fwsvc::alive();
        let now_ms = Instant::now().as_millis();
        if !healthy_cleared && now_ms >= fwsvc::HEALTHY_AFTER_MS {
            healthy_cleared = true;
            fwsvc::clear_watchdog_boots();
        }
        #[cfg(feature = "demo-reel")]
        if now_ms >= fwsvc::HEALTHY_AFTER_MS {
            crash::clear_starts();
        }
        // Anything that can change the picture sets this; the check at the bottom is the only
        // place that draws.
        let mut dirty = false;
        // A key or a gesture arrived in this pass.
        let mut input = false;

        // Auto-off, the ignored-key cue, animation frames, the menu idle return and the idle
        // save run on the shell's clock, every `FRAME_MS`, not on input.
        if now_ms.saturating_sub(last_tick) >= FRAME_MS {
            // FRANKENPLISP: in step with the clock, not with when the last frame was done: 20 a second, not 18.
            let in_step = cfg!(feature = "board-frankenplisp") && now_ms - last_tick < 2 * FRAME_MS;
            last_tick = if in_step { last_tick + FRAME_MS } else { now_ms };
            #[cfg(not(feature = "demo-reel"))]
            shell.tick(&mut svc);
            #[cfg(feature = "demo-reel")]
            {
                use calc_fw_rp2350::{front::Mode, mute};
                front_tick(&mut front, &mut reel, &shell, &mut svc, &mut tx);
                if front.start.take_mute() {
                    say(&mut tx, "MUTE 0 was held at the start");
                    mute::mute(&mut shell, &mut svc);
                }
                let gain = mute::gain(front.mode, shell.is_off(), &mut svc);
                if sound::set_gain(gain) {
                    say(&mut tx, if gain == 0 { "SPEAKER off" } else { "SPEAKER on" });
                }
                let command = usb::command();
                match command {
                    Some(b's') => log_screen(),
                    Some(b'k') => front.force_test(now_ms),
                    Some(b'm') => mute::toggle(&mut shell, &mut svc),
                    Some(b'n' | b'b' | b'p') => front.mode = Mode::Demo,
                    _ => {}
                }
                match front.mode {
                    Mode::Demo => reel_tick(&mut reel, &mut shell, &mut svc, &mut tx, command),
                    Mode::Hand => {
                        TICK_FROM.store(Instant::now().as_millis() as u32, Ordering::Relaxed);
                        shell.tick(&mut svc);
                        while let Some(sound) = shell.take_app_sound() {
                            sound::play(sound);
                        }
                    }
                    Mode::Test => {}
                }
                if front.mode != Mode::Demo {
                    // `franken_keepalive` watches the demo's ticks alone: a sum may take as long as it likes.
                    TICK_FROM.store(0, Ordering::Relaxed);
                }
            }
            // Staged preference changes are written after the same idle time as the editor's
            // state, or when the device goes off (not inside the gesture that changed them).
            let at_once = shell.is_off();
            // A mute is written in the frame after it: the plug may be pulled as soon as it is quiet.
            #[cfg(feature = "demo-reel")]
            let at_once = {
                let sound = calc_fw_rp2350::mute::sound_on(&mut svc);
                at_once | (core::mem::replace(&mut sound_was, sound) != sound)
            };
            svc.with(|s| s.flush_prefs_if_due(now_ms, at_once));
            dirty = true;
        }
        let errs = fwsvc::SAVE_ERRORS.load(Ordering::Relaxed);
        if errs != save_errors_seen {
            save_errors_seen = errs;
            say(&mut tx, "!! save failed");
        }

        // TODO(hardware): scan() reads columns right after driving a row low with no settle delay;
        // the rows are `rowpin::RowPin`s, so a settle can go in `RowDrive::drive_low` if FW-1 shows
        // a missed LOW (the release side already has its HIGH pulse, WS-FW-4).
        // Keys come from the matrix scan here every tick; gestures arrive from the 1 ms task
        // through `GESTURES`. Drain everything pending, then draw and flush ONCE: the flush is
        // slow and per-event flushes would make a fast spin lag behind the wheel.
        // Pass 0 is the keys, pass 1 the gestures. Keys go first, so a key that starts an
        // evaluation while a `LongPress` is already queued still sees `LONG_PENDING` and is
        // cancelled (arrival order between the two sources is not known). When that happened,
        // the turns and clicks queued meanwhile are dropped before pass 1 takes the queue.
        for pass in 0..2u8 {
            let mut evs: Vec<Ev> = Vec::new();
            if pass == 0 {
                let mut key_events: Vec<KeyEvent> = Vec::new();
                #[cfg(not(any(feature = "board-pb1-two-wheels", feature = "board-frankenplisp")))]
                {
                    key_events.extend(keypad.scan().map(KeyEvent::Down));
                    key_events.extend(core::iter::from_fn(|| keypad.take_release()).map(KeyEvent::Up));
                }
                #[cfg(any(feature = "board-pb1-two-wheels", feature = "board-frankenplisp"))]
                while let Some(e) = KEYS.lock(|q| q.borrow_mut().pop()) {
                    key_events.push(e);
                }
                #[cfg(feature = "demo-reel")]
                key_events.retain(|e| front.takes(now_ms, calc_fw_rp2350::front::Act::Key(*e)));
                for e in key_events {
                    let k = match e {
                        KeyEvent::Down(k) => k,
                        KeyEvent::Up(k) => {
                            evs.extend(release_input(k).map(Ev::In));
                            continue;
                        }
                    };
                    // The C press that cancelled an evaluation must not also act as C (or start a
                    // hold). (`Keypad` has no way to be told the key is already held, so its press
                    // edge is dropped here: the first C within 600 ms of the cancel. A release
                    // before the keypad saw it expires. The matching `KeyUp` then reaches the
                    // shell with no press pending, which does nothing.)
                    let swallow = k == Key::C && swallow_c_until.is_some_and(|t| now_ms < t);
                    if swallow {
                        swallow_c_until = None;
                    } else {
                        evs.push(Ev::In(press_input(k)));
                    }
                }
                if swallow_c_until.is_some_and(|t| now_ms >= t) {
                    swallow_c_until = None;
                }
                #[cfg(feature = "uart-keys")]
                if evs.is_empty() && GQ.lock(|q| q.borrow().is_empty()) {
                    // Test only (`uart-keys`): one UART byte per tick becomes an input.
                    match rx.read() {
                        Ok(b'\r') | Ok(b'\n') => evs.push(Ev::In(Input::Key(Key::Eq))),
                        Ok(0x08) | Ok(0x7f) => evs.push(Ev::In(Input::Key(Key::Del))),
                        Ok(b) if (0x20..0x7f).contains(&b) => {
                            evs.push(Ev::In(Input::Text(b as char)))
                        }
                        Ok(_) | Err(_) => {}
                    }
                }
            } else {
                if fwsvc::LONG_CANCELLED.swap(false, Ordering::AcqRel) {
                    GQ.lock(|q| q.borrow_mut().purge_before_long());
                }
                // `LONG_PENDING` follows the queue, updated under the same lock as each take.
                while let Some(g) = GQ.lock(|q| {
                    let mut q = q.borrow_mut();
                    let g = q.pop();
                    LONG_PENDING.store(q.has_long(), Ordering::Release);
                    g
                }) {
                    #[cfg(feature = "demo-reel")]
                    if !front.takes(now_ms, calc_fw_rp2350::front::Act::Wheel(g.1)) {
                        continue;
                    }
                    evs.push(Ev::G(g.0, g.1));
                }
            }
            // The person's, not the demo's: a sum may take longer than `franken_keepalive` allows a demo tick.
            #[cfg(feature = "demo-reel")]
            if !evs.is_empty() {
                TICK_FROM.store(0, Ordering::Relaxed);
            }
            for ev in evs.iter() {
                dirty = true;
                input = true;
                // The UART lines describe the Calculator; in the menu or another app they stay quiet.
                let in_calc = shell.current_id() == AppId::CALCULATOR
                    && !shell.menu_open()
                    && !shell.is_off();
                // No view: the Calculator is unloaded (another app is in front), and prints nothing.
                let before = String::from(shell.calculator_view().map_or("", |v| v.buffer));
                let had_text = !before.trim().is_empty();
                // The sampler may scan C while this runs; it never overlaps a `Keypad::scan`.
                CANCEL.store(false, Ordering::Release);
                BUSY.store(true, Ordering::Release);
                match ev {
                    Ev::In(i) => shell.input(*i, &mut svc),
                    Ev::G(side, g) => shell.gesture(*g, *side, &mut svc),
                }
                BUSY.store(false, Ordering::Release);
                fwsvc::alive();
                if fwsvc::C_CANCELLED.swap(false, Ordering::AcqRel) {
                    swallow_c_until = Some(Instant::now().as_millis() + 600);
                }
                if in_calc && let Some(v) = shell.calculator_view() {
                    match ev {
                        Ev::In(Input::Key(Key::Eq)) => {
                            // Eq on an empty/blank buffer is a no-op and prints nothing (§8).
                            if had_text {
                                if let Some(e) = v.history.last() {
                                    say(&mut tx, &e.output_line());
                                }
                            }
                        }
                        Ev::In(Input::Key(_) | Input::Hold(_) | Input::Text(_)) => {
                            say(&mut tx, &format!("BUF {}", v.buffer))
                        }
                        // C acts at release (a short press) or at key-down (SHIFT+C = AC): print BUF
                        // exactly when the buffer changed, never for the press that starts a hold.
                        // A wheel click that recalls history changes it too.
                        Ev::In(Input::KeyDown(_) | Input::KeyUp(_)) | Ev::G(..) => {
                            if v.buffer != before.as_str() {
                                say(&mut tx, &format!("BUF {}", v.buffer))
                            }
                        }
                        // Never produced here: the wheel pins reach the shell only as recognizer
                        // gestures (`Ev::G`). This arm exists for the exhaustive match.
                        Ev::In(Input::Encoder(_)) => {}
                    }
                }
            }
        }
        if dirty {
            USES_DCLICK.store(shell.uses_double_click(), Ordering::Release);
            if shell.menu_open() != last_menu {
                last_menu = shell.menu_open();
                say(&mut tx, if last_menu { "MENU open" } else { "MENU close" });
            }
            if shell.current_id() != last_app {
                last_app = shell.current_id();
                say(&mut tx, &format!("APP {}", last_app.0));
            }
        }
        // Off and quiet: sleep until a key or the wheel switch (`sleep`). The panel is off already
        // (`lit`), and the snapshot and preferences are saved first, for a cell that goes flat.
        // (The half-typed line, definitions and a running app are only in RAM.)
        let busy = input || lit || svc.with(|s| s.prefs_unsaved()) || GQ.lock(|q| !q.borrow().is_empty());
        if cfg!(feature = "true-sleep")
            && sleep_gate.step(now_ms, shell.is_off(), busy)
        {
            shell.flush(&mut svc);
            tx.blocking_flush().ok();
            fwsvc::feed_watchdog();
            if sleep::enter() {
                sleep_gate.reset();
            } else {
                sleep_gate.refused();
            }
            fwsvc::feed_watchdog();
            // The wake key is still down: the next scans debounce it and hand it to the shell.
            ticker.reset();
            continue;
        }
        if !dirty {
            continue;
        }

        #[cfg(feature = "profile")]
        profile::mark(profile::Part::Draw);
        #[cfg(feature = "demo-reel")]
        if front.mode == calc_fw_rp2350::front::Mode::Test {
            render_test(&front.test);
            continue;
        }
        #[cfg(feature = "board-frankenplisp")]
        let _sent = render_sharp(&shell);
        #[cfg(feature = "profile")]
        profile::mark(if _sent { profile::Part::Rest } else { profile::Part::Same });
        // As below: drop the scan periods the blocking write took. Not in the demo: its keys are read elsewhere
        // (`keys`), and a reset puts off the next picture by up to 5 ms.
        #[cfg(all(feature = "board-frankenplisp", not(feature = "demo-reel")))]
        if _sent {
            ticker.reset();
        }

        // Any key wakes the device: light the panel again before drawing the restored screen.
        #[cfg(not(feature = "board-frankenplisp"))]
        let off = shell.is_off();
        #[cfg(not(feature = "board-frankenplisp"))]
        if off == lit {
            lit = !off;
            #[cfg(not(feature = "board-pb1"))]
            display.set_display_on(lit).ok();
            #[cfg(feature = "board-pb1")]
            display.set_power_save(!lit).ok();
        }
        #[cfg(not(feature = "board-frankenplisp"))]
        fb.clear();
        #[cfg(not(any(feature = "board-pb1", feature = "board-frankenplisp")))]
        render_shell_status(&shell.view(), &shell.status(), &mut fb).ok();
        #[cfg(feature = "board-pb1")]
        render_shell_status_caps(&shell.view(), &shell.status(), pb1_caps(), &mut fb).ok();
        #[cfg(not(feature = "board-frankenplisp"))]
        if fb != shown {
            #[cfg(not(feature = "board-pb1"))]
            {
                render_shell_status(&shell.view(), &shell.status(), &mut display).ok();
                display.flush().ok();
            }
            // The whole frame, 1,048 bytes on SPI (WS-FW-3: at most 2 ms).
            #[cfg(feature = "board-pb1")]
            display.flush(&fb).ok();
            shown.clone_from(&fb);
            // The blocking flush takes far longer than one scan period; drop the missed ticks so
            // the debounce window stays DEBOUNCE_SCANS * SCAN_PERIOD_MS instead of a burst of scans.
            ticker.reset();
        }
    }
}

/// The display test build (feature `panel-test`, PANEL-TEST.md; `hw/perfboard-calc/ASSEMBLY.md`
/// step 4.9): UART, then the panel shows `calc_fw_rp2350::panel_test::draw`'s image and steps
/// the contrast through `CONTRAST_STEPS` forever, one UART line per step. No flash store, no
/// keys, no wheel, no watchdog.
#[cfg(feature = "panel-test")]
#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    use calc_fw_rp2350::panel_test;
    {
        static mut HEAP_MEM: [MaybeUninit<u8>; HEAP_SIZE] = [MaybeUninit::uninit(); HEAP_SIZE];
        // Through `inner()`, never through the meter (§18.3).
        unsafe { HEAP.inner().init(&raw mut HEAP_MEM as usize, HEAP_SIZE) }
    }
    assert!(crash::layout_ok());
    crash::arm();

    let p = embassy_rp::init(Default::default());
    // A watchdog left running by an earlier build (the calculator starts a 1 s one) may survive
    // the probe's reset. This build feeds nothing, so stop it, or the test reboots every second.
    embassy_rp::watchdog::Watchdog::new(p.WATCHDOG).stop();
    {
        use embassy_rp::gpio::Pin;
        assert!(p.PIN_0.pin() == FW_UART_TX && p.PIN_1.pin() == FW_UART_RX);
        assert!(
            [p.PIN_2.pin(), p.PIN_3.pin(), p.PIN_4.pin(), p.PIN_5.pin(), p.PIN_28.pin()]
                == pb1::DISPLAY_PINS
        );
    }
    let mut ucfg = uart::Config::default();
    ucfg.baudrate = 115_200;
    let (mut tx, _rx) = Uart::new_blocking(p.UART0, p.PIN_0, p.PIN_1, ucfg).split();

    let mut display = pb1_display(p.SPI0, p.PIN_2, p.PIN_3, p.PIN_4, p.PIN_5, p.PIN_28);
    let mut fb = Fb::default();
    panel_test::draw(&mut fb);
    display.flush(&fb).ok();

    say(&mut tx, "BOOT");
    if let Some(kind) = crash::take() {
        say(&mut tx, &format!("CRASH {kind}"));
    }
    let cfg = display.config();
    say(
        &mut tx,
        &format!(
            "PANEL-TEST NHD-C12864FA ST7565R 128x64 SPI {} Hz, column offset {}, ADC {}, COM {}, ratio {}",
            pb1::SPI_HZ,
            cfg.col_offset,
            if cfg.adc_reverse { "reverse" } else { "normal" },
            if cfg.com_reverse { "reverse" } else { "normal" },
            cfg.resistor_ratio,
        ),
    );
    let mut i = 0;
    loop {
        display.set_contrast(panel_test::CONTRAST_STEPS[i]).ok();
        let (line, n) = panel_test::step_line(i);
        say(&mut tx, core::str::from_utf8(&line[..n]).unwrap_or("CONTRAST ?"));
        embassy_time::Timer::after_millis(panel_test::STEP_MS).await;
        i = (i + 1) % panel_test::CONTRAST_STEPS.len();
    }
}

/// What the save-storm build needs from the display: show the counter `n`, big, and flush.
#[cfg(feature = "fw1-savestorm")]
trait CounterDisplay {
    fn show_counter(&mut self, n: u32);
}

/// FONT_10X20 text at (0, 6) into any `DrawTarget` (fits the 128x32 and the 128x64 panel).
#[cfg(feature = "fw1-savestorm")]
fn draw_counter<D: embedded_graphics::draw_target::DrawTarget<Color = embedded_graphics::pixelcolor::BinaryColor>>(
    target: &mut D,
    n: u32,
) {
    use embedded_graphics::mono_font::MonoTextStyle;
    use embedded_graphics::mono_font::ascii::FONT_10X20;
    use embedded_graphics::pixelcolor::BinaryColor;
    use embedded_graphics::prelude::*;
    use embedded_graphics::text::{Baseline, Text};
    let style = MonoTextStyle::new(&FONT_10X20, BinaryColor::On);
    Text::with_baseline(&format!("{n}"), Point::new(0, 6), style, Baseline::Top)
        .draw(target)
        .ok();
}

#[cfg(all(
    feature = "fw1-savestorm",
    not(any(feature = "board-pb1", feature = "board-frankenplisp"))
))]
impl<DI: WriteOnlyDataCommand> CounterDisplay
    for Ssd1306<DI, DisplaySize128x32, BufferedGraphicsMode<DisplaySize128x32>>
{
    fn show_counter(&mut self, n: u32) {
        self.clear_buffer();
        draw_counter(self, n);
        self.flush().ok();
    }
}

/// The ST7565R keeps no buffer of its own: a frame buffer is drawn and then flushed to it.
#[cfg(all(feature = "fw1-savestorm", feature = "board-pb1"))]
struct Pb1Counter<'a> {
    display: &'a mut Pb1Display,
    fb: Fb,
}

#[cfg(all(feature = "fw1-savestorm", feature = "board-pb1"))]
impl CounterDisplay for Pb1Counter<'_> {
    fn show_counter(&mut self, n: u32) {
        self.fb.clear();
        draw_counter(&mut self.fb, n);
        self.display.flush(&self.fb).ok();
    }
}

/// One save-storm line (`calc_fw_rp2350::savestorm` makes it, `\r\n` included). Waits until the
/// last bit is on the wire, so the log order is the order of events: `SAVE+ n` is out before
/// the save of `n` touches the flash.
#[cfg(feature = "fw1-savestorm")]
fn put(tx: &mut UartTx<'_, uart::Blocking>, line: &str) {
    for chunk in line.as_bytes().chunks(32) {
        fwsvc::feed_watchdog();
        tx.blocking_write(chunk).ok();
    }
    tx.blocking_flush().ok();
    while tx.busy() {}
}

/// The `fw1-savestorm` test build (`docs/plans/fw1-prep.md` §2, `calc-fw-rp2350/FW-1.md` §5,
/// §6): BOOT, CRASH, LOAD, WEAK, then a save through the real `Store` about every 200 ms, with
/// `SAVE+` before and `SAVE` / `SAVE!` after, and `n` on the display. No keys, no shell.
///
/// It never returns (the body is an endless loop). The return type hands the flash back only so
/// that `main`'s normal code after the call compiles unchanged, with no `#[cfg(not(feature))]`
/// around it: with `-> !`, the borrow checker still rejects the moved flash in that dead code.
#[cfg(feature = "fw1-savestorm")]
async fn savestorm_run(
    tx: &mut UartTx<'_, uart::Blocking>,
    flash: fwsvc::RpFlash,
    skip_state: bool,
    mut healthy_cleared: bool,
    display: &mut impl CounterDisplay,
) -> fwsvc::RpFlash {
    use calc_fw_rp2350::savestorm as ss;
    use calc_fw_rp2350::lstore::LfsStore;
    use embassy_time::Timer;

    put(tx, &ss::line_boot());
    // §18.7: once after BOOT, if the previous run ended in a crash; the note is cleared.
    if let Some(kind) = crash::take() {
        put(tx, &ss::line_crash(kind));
    }
    if skip_state {
        say(
            tx,
            "!! 3 watchdog resets in a row: starting without the saved state",
        );
    }

    // The real store on the real region. Always read-once: a read-twice repair would rewrite a
    // weak record before the WEAK check below could count it.
    let mut store = LfsStore::<_, false>::open(fwsvc::RpStore::new(flash), skip_state);
    fwsvc::feed_watchdog();
    let restored = match store.load_state_accepted() {
        None => {
            put(tx, &ss::line_load_none());
            None
        }
        Some((state, _)) if ss::counter(&state).is_none() => {
            // Only a state from another build is this short; it carries no counter.
            say(
                tx,
                &format!(
                    "!! saved state of {} B is not a save-storm state",
                    state.len()
                ),
            );
            put(tx, &ss::line_load_none());
            None
        }
        Some((state, acc)) => {
            let n = ss::counter(&state).unwrap_or(0);
            put(tx, &ss::line_load(n, ss::state_crc(&state)));
            if !ss::is_storm_state(&state) {
                say(
                    tx,
                    &format!("!! saved state is not the state of counter {n}"),
                );
            }
            // Weak bits (CADR-0059 decision 4): read the accepted record again, through the
            // load's own path (`LfsStore::reread` -> `RpStore::read` -> embassy-rp
            // `blocking_read`). That path is a copy from the cached XIP window at 0x1000_0000,
            // so the whole XIP cache is invalidated before each read (boot ROM
            // `flash_flush_cache`: invalidate only, safe while running from flash) and every
            // read comes from the flash chip. A failed read counts as a differing read.
            // The flush is invalidate-only (embassy-rp 0.10 `rom_data/rp235x.rs:338`), so it also
            // evicts cached code lines (they are fetched again; slower, not wrong). The other way
            // is the uncached alias XIP_NOCACHE_NOALLOC_BASE (0x1400_0000), not used: §2 wants
            // the load's own read path.
            let len = acc.len();
            let reads = (0..ss::WEAK_READS).map(|_| {
                fwsvc::feed_watchdog();
                // SAFETY: a boot ROM call that only invalidates XIP cache lines; no other core,
                // no DMA and no cache-as-SRAM use in this build.
                unsafe { embassy_rp::rom_data::flash_flush_cache() };
                store.reread()
            });
            let k = ss::weak_count(&acc, reads);
            put(tx, &ss::line_weak(k, ss::WEAK_READS, len));
            Some(n)
        }
    };

    let mut n = ss::next_n(restored);
    loop {
        let start = Instant::now();
        fwsvc::feed_watchdog();
        if !healthy_cleared && start.as_millis() >= fwsvc::HEALTHY_AFTER_MS {
            healthy_cleared = true;
            fwsvc::clear_watchdog_boots();
        }
        let state = ss::state(n);
        put(tx, &ss::line_save_start(n));
        // `RpStore` feeds the watchdog at each flash operation.
        let r = store.save_state(&state);
        fwsvc::feed_watchdog();
        match r {
            Ok(()) => put(tx, &ss::line_save_ok(n, ss::state_crc(&state))),
            Err(_) => put(tx, &ss::line_save_err(n)),
        }
        display.show_counter(n);
        fwsvc::feed_watchdog();
        n = ss::next_n(Some(n));
        // One save starts every `SAVE_PERIOD_MS`; a save that took longer starts the next at once.
        Timer::at(start + Duration::from_millis(ss::SAVE_PERIOD_MS)).await;
    }
}
