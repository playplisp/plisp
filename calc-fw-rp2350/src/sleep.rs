//! True sleep while the device is off (OFF and auto-off): the chip goes DORMANT (every clock
//! stopped, SRAM kept) until a key or the wheel switch is pressed, then goes on where it was. The
//! user sees what OFF promises: any key wakes into the exact previous state (CONTRACTS §14.5).
//!
//! - **When** (`SleepGate`): the device is off and nothing has happened for `QUIET_MS`. `enter`
//!   refuses while a key is down (the C that was held to turn the device off); its release starts
//!   the quiet time again. A key that stays down is tried again only every `REFUSED_MS`.
//! - **Wake** (`enter`): every row is driven LOW and the columns have pull-ups, so any key pulls a
//!   column LOW; the wheel switch does the same on its own pin. A falling edge on any of them
//!   wakes the chip. Turning the wheel does not: it turns in a bag.
//! - **Time stands still.** The timer stops in DORMANT, so `now_ms`, the auto-off and an app's
//!   clock do not see the sleep.
//! - **Not measured.** The current, and that the chip wakes, need a board (FW-1 §7). So
//!   it is behind the feature `true-sleep`. A tap shorter than about 30 ms may wake the chip and
//!   be gone before the key is debounced; the chip then sleeps again.
//!
//! DORMANT is not the lowest state: the POWMAN states draw less but lose the registers, so a wake
//! is a reset (docs/workstreams/WS-FW/sleep.md).

// On the two-wheel handheld GP6..GP10 are the key chip's bus and the left wheel, not matrix rows.
#[cfg(all(feature = "true-sleep", feature = "board-pb1-two-wheels"))]
compile_error!("true-sleep does not know the two-wheel handheld's wake pins yet");

/// Off and quiet for this long before the chip sleeps (ms). It also bounds how long the device
/// stays up after a wake that brought no key (a bounce).
pub const QUIET_MS: u64 = 500;

/// The quiet time after a refused sleep (a key or the wheel switch is stuck down).
pub const REFUSED_MS: u64 = 5_000;

/// Decides when to sleep. `step` once per main-loop pass.
#[derive(Default)]
pub struct SleepGate {
    quiet_since: Option<u64>,
    refused: bool,
}

impl SleepGate {
    /// `busy`: a key or gesture arrived in this pass, or is queued, or something is not saved yet.
    pub fn step(&mut self, now_ms: u64, off: bool, busy: bool) -> bool {
        if !off || busy {
            self.reset();
            return false;
        }
        let since = *self.quiet_since.get_or_insert(now_ms);
        now_ms.saturating_sub(since) >= if self.refused { REFUSED_MS } else { QUIET_MS }
    }

    /// Count the quiet time from the start again (after a sleep).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// A key is down: wait `REFUSED_MS`, or for the next input.
    pub fn refused(&mut self) {
        self.quiet_since = None;
        self.refused = true;
    }
}

/// The GPIOs whose falling edge wakes the chip: the columns and the wheel switch.
pub fn wake_mask() -> u32 {
    use calc_device::pins::{COL_PINS, ENC_SW};
    COL_PINS.iter().fold(1 << ENC_SW, |m, p| m | 1 << p)
}

/// Sleep until a key or the wheel switch. `false`: one is down already, so it did not sleep.
/// Call with the display off and nothing left to send on the UART.
#[cfg(target_os = "none")]
pub fn enter() -> bool {
    use crate::rowpin::{RawSio, RowDrive, SioRow, release_with_pulse};
    use calc_device::pins::ROW_PINS;
    use embassy_rp::pac::IO_BANK0;

    let mask = wake_mask();
    // 1 us at 150 MHz is 150 cycles; the columns only have pull-ups, so give them 100 us.
    const SETTLE_CYCLES: u32 = 15_000;
    let edges = |pin: usize, on: bool| {
        // Edge bits are write-1-to-clear: drop what was latched before, or after.
        IO_BANK0.intr(pin / 8).write(|w| w.set_edge_low(pin % 8, true));
        let inte = IO_BANK0.int_dormant_wake().inte(pin / 8);
        inte.modify(|w| w.set_edge_low(pin % 8, on));
    };
    let pins = || (0..32usize).filter(move |p| mask & 1 << p != 0);
    // The 1 ms task must not run: RAM is in its retention state around the sleep.
    critical_section::with(|_| {
        let mut rows = ROW_PINS.map(|p| SioRow { sio: RawSio, bit: 1 << p });
        rows.iter_mut().for_each(|r| r.drive_low());
        cortex_m::asm::delay(SETTLE_CYCLES);
        pins().for_each(|p| edges(p, true));
        // Read after the edges are armed: a press from here on is latched and wakes at once.
        let idle = RawSio::gpio_in() & mask == mask;
        if idle {
            embassy_rp::clocks::dormant_sleep();
        }
        pins().for_each(|p| edges(p, false));
        // All off first, then the HIGH pulses: no row is HIGH while another is LOW (WS-FW-4).
        rows.iter_mut().for_each(|r| r.release());
        rows.iter_mut().for_each(release_with_pulse);
        idle
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleeps_only_after_a_quiet_time_off() {
        let mut g = SleepGate::default();
        assert!(!g.step(0, false, false), "on");
        assert!(!g.step(10, true, false), "just went off");
        assert!(!g.step(10 + QUIET_MS - 1, true, false));
        assert!(g.step(10 + QUIET_MS, true, false));
    }

    #[test]
    fn activity_unsaved_data_and_waking_start_the_quiet_time_again() {
        let mut g = SleepGate::default();
        g.step(0, true, false);
        assert!(!g.step(QUIET_MS, true, true), "the C that turned it off is released");
        assert!(!g.step(QUIET_MS + 5, true, false));
        assert!(!g.step(2 * QUIET_MS, true, false), "counts from the release");
        assert!(g.step(2 * QUIET_MS + 5, true, false));
        g.reset();
        assert!(!g.step(3 * QUIET_MS, true, false), "a wake gives a new quiet time");
        assert!(!g.step(9 * QUIET_MS, false, false), "a key turned it on");
        assert!(!g.step(9 * QUIET_MS + 1, true, false));
    }

    #[test]
    fn a_stuck_key_is_tried_rarely_and_input_ends_that() {
        let mut g = SleepGate::default();
        g.step(0, true, false);
        assert!(g.step(QUIET_MS, true, false));
        g.refused();
        assert!(!g.step(1_000, true, false));
        assert!(!g.step(1_000 + QUIET_MS, true, false));
        assert!(g.step(1_000 + REFUSED_MS, true, false));
        g.refused();
        g.step(10_000, true, true);
        g.step(10_005, true, false);
        assert!(g.step(10_005 + QUIET_MS, true, false));
    }

    #[test]
    fn every_column_and_the_wheel_switch_wake_and_nothing_else() {
        use calc_device::pins::*;
        let m = wake_mask();
        assert_eq!(m.count_ones() as usize, COL_PINS.len() + 1);
        assert!(COL_PINS.iter().chain(&[ENC_SW]).all(|p| m & 1 << p != 0));
        assert!(ROW_PINS.iter().chain(&[ENC_A, ENC_B]).all(|p| m & 1 << p == 0));
    }
}
