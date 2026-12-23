//! The sampling profiler (feature `profile`, the demo image only): 500 times a second a timer notes where the program
//! is and which p'lisp function runs (`calc_core::prof`), and the main loop notes when each part of a picture starts.
//! The log goes out over USB when the app ends; `profile.py` makes the budget of a picture from it and the ELF file.
//!
//! One word each. A sample: `region << 30 | offset / 2 << 8 | function`, region 0 the ROM, 1 the flash, 2 the RAM.
//! A mark: `3 << 30 | part << 26 | microseconds` (the low 26 bits of the clock).
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use embassy_rp::interrupt::{InterruptExt, Priority};
use embassy_rp::pac;
use embassy_time::Instant;

/// 24 KB: ten seconds of samples and marks.
const WORDS: usize = 6144;
static LOG: [AtomicU32; WORDS] = [const { AtomicU32::new(0) }; WORDS];
static LEN: AtomicU32 = AtomicU32::new(0);
static ON: AtomicBool = AtomicBool::new(false);
/// 2 ms, less a prime-ish bit, so that the samples do not run in step with the 1 ms and 5 ms timers.
pub const PERIOD_US: u32 = 1_987;

/// What the main loop does from here on.
#[derive(Clone, Copy)]
#[repr(u32)]
pub enum Part {
    /// The app's turn (`Reel::tick`): its update and its view.
    App = 1,
    /// Drawing the app's list and doubling the picture; sending what the DMA does not.
    Draw = 2,
    /// Back in the main loop: the picture is on its way.
    Rest = 3,
    /// As `Rest`, and nothing was sent: the picture was the same.
    Same = 4,
}

fn push(word: u32) {
    let at = LEN.fetch_add(1, Relaxed) as usize;
    if let Some(slot) = LOG.get(at) {
        slot.store(word, Relaxed);
    }
}

pub fn mark(part: Part) {
    if ON.load(Relaxed) {
        push(3 << 30 | (part as u32) << 26 | Instant::now().as_micros() as u32 & 0x03FF_FFFF);
    }
}

// The interrupted program counter is the seventh word of the frame the hardware pushed (thread and
// handler mode share one stack here).
core::arch::global_asm!(
    ".section .text.TIMER1_IRQ_0,\"ax\"",
    ".global TIMER1_IRQ_0",
    ".type TIMER1_IRQ_0,%function",
    ".thumb_func",
    "TIMER1_IRQ_0:",
    "ldr r0, [sp, #24]",
    "b {sample}",
    sample = sym sample,
);

extern "C" fn sample(pc: u32) {
    let t = pac::TIMER1;
    t.intr().write(|w| w.set_alarm(0, true));
    t.alarm(0).write_value(t.timerawl().read().wrapping_add(PERIOD_US));
    let region = match pc >> 28 {
        0 => 0,
        1 => 1,
        _ => 2,
    };
    push(region << 30 | (pc >> 1 & 0x003F_FFFF) << 8 | u32::from(calc_core::prof::current()));
}

/// Starts a new log. Call it with no p'lisp function running.
pub fn start() {
    LEN.store(0, Relaxed);
    calc_core::prof::clear();
    ON.store(true, Relaxed);
    // embassy starts the 1 us tick of TIMER0 only.
    let ticks = pac::TICKS;
    ticks.timer1_cycles().write(|w| w.0 = ticks.timer0_cycles().read().0);
    ticks.timer1_ctrl().write(|w| w.set_enable(true));
    let t = pac::TIMER1;
    t.inte().write(|w| w.set_alarm(0, true));
    t.alarm(0).write_value(t.timerawl().read().wrapping_add(PERIOD_US));
    pac::Interrupt::TIMER1_IRQ_0.set_priority(Priority::P1);
    // SAFETY: the handler above only reads the timer and writes atomics.
    unsafe { pac::Interrupt::TIMER1_IRQ_0.enable() };
}

/// Ends the log and sends it, if one was running: about a quarter of a second.
pub fn stop(app: &str) {
    if !ON.swap(false, Relaxed) {
        return;
    }
    pac::Interrupt::TIMER1_IRQ_0.disable();
    send(app);
}

/// `None`: no host reads.
fn send(app: &str) -> Option<()> {
    let all = LEN.load(Relaxed) as usize;
    let mut line = heapless::String::<272>::new();
    let send = |line: &str| crate::usb::log_all(line).then_some(());
    write!(line, "PROF {app} words {all} of {WORDS} period {PERIOD_US}").ok();
    send(&line)?;
    for (n, name) in calc_core::prof::names().iter().enumerate() {
        line.clear();
        write!(line, "PF {} {name}", n + 1).ok();
        send(&line)?;
    }
    for words in LOG[..all.min(WORDS)].chunks(32) {
        line.clear();
        line.push_str("PS ").ok();
        for w in words {
            write!(line, "{:08x}", w.load(Relaxed)).ok();
        }
        send(&line)?;
    }
    send("PEND")
}
