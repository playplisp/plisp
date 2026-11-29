//! The perfboard handheld P-CALC-PB1 (`hw/perfboard-calc/WIRING.md`): its display pins, panel and
//! SPI clock. The firmware uses them with the cargo feature `board-pb1`; the constants are not
//! feature-gated, so the host tests check them.
//!
//! The pin numbers come from the one pin table, `calc_device::pins` (`DISP_*`, WS-PL-1, CONTRACTS
//! §12.4); the names here say what each pin does on this board. The const assert below keeps them
//! clear of every other pin that `calc_device::pins` and the sound driver use.
use crate::audio;
use crate::st7565::{self, PanelConfig};
use calc_board::DisplayProfile;
use calc_device::pins;

/// Display SCL (display pin 12, D6) on SPI0 SCK.
pub const DISPLAY_SCK: u8 = pins::DISP_SCK;
/// Display SI (display pin 13, D7) on SPI0 TX.
pub const DISPLAY_MOSI: u8 = pins::DISP_TX;
/// Display A0, data/command (display pin 3).
pub const DISPLAY_DC: u8 = pins::DISP_A0;
/// Display CS1B (display pin 1), driven as a GPIO by the driver (it sits on SPI0 CSn).
pub const DISPLAY_CS: u8 = pins::DISP_CS;
/// Display /RES (display pin 2).
pub const DISPLAY_RST: u8 = pins::DISP_RES;

/// The five display pins.
pub const DISPLAY_PINS: [u8; 5] = [DISPLAY_SCK, DISPLAY_MOSI, DISPLAY_DC, DISPLAY_CS, DISPLAY_RST];

/// The panel's profile (CADR-0053) and its controller facts.
pub const PANEL: DisplayProfile = calc_board::NHD_C12864FA;
pub const PANEL_CONFIG: PanelConfig = st7565::NHD_C12864FA;

/// SPI clock requested for the display. 12.5 MHz: the RP2350's 150 MHz peripheral clock divides
/// to it exactly (150 / 12), it is at least the 10 MHz that WS-FW-3's 2 ms flush budget asks
/// for (1,048 bytes = 8,384 bits = 0.67 ms of clock), and it keeps 37 % below the datasheet's
/// 20 MHz limit (`st7565::SPI_MAX_HZ`) for the 30 AWG wires on the perfboard.
pub const SPI_HZ: u32 = 12_500_000;

const fn in_list(p: u8, list: &[u8]) -> bool {
    let mut i = 0;
    while i < list.len() {
        if list[i] == p {
            return true;
        }
        i += 1;
    }
    false
}

/// True when `p` is a pin that the keys, the wheel, the UART or sound already use.
pub const fn is_taken(p: u8) -> bool {
    in_list(p, &pins::ROW_PINS)
        || in_list(p, &pins::COL_PINS)
        || p == pins::ENC_A
        || p == pins::ENC_B
        || p == pins::ENC_SW
        || p == pins::UART_TX
        || p == pins::UART_RX
        || p == audio::PIN_BCLK
        || p == audio::PIN_LRCLK
        || p == audio::PIN_DIN
        || p == audio::PIN_AMP_SD_RESERVED
}

// The board profile (`calc-board`) and the flat tables the firmware still reads say the same.
const _: () = {
    use calc_board::{DisplayPins, Keys, PB1};
    let Keys::Matrix { rows, cols } = PB1.keys else { panic!() };
    let mut i = 0;
    while i < rows.len() {
        assert!(rows[i] == pins::ROW_PINS[i]);
        i += 1;
    }
    i = 0;
    while i < cols.len() {
        assert!(cols[i] == pins::COL_PINS[i]);
        i += 1;
    }
    assert!(PB1.right.a == pins::ENC_A && PB1.right.b == pins::ENC_B && PB1.right.sw == pins::ENC_SW);
    assert!(PB1.uart_tx == pins::UART_TX && PB1.uart_rx == pins::UART_RX);
    let DisplayPins::I2c { sda, scl } = calc_board::SSD1306_DEV.display else { panic!() };
    assert!(sda == pins::I2C_SDA && scl == pins::I2C_SCL);
    let DisplayPins::Spi { sck, tx, a0, cs, res } = PB1.display else { panic!() };
    let d = [sck, tx, a0, cs, res];
    i = 0;
    while i < d.len() {
        assert!(d[i] == DISPLAY_PINS[i]);
        i += 1;
    }
    let s = PB1.sound;
    assert!(s.bclk == audio::PIN_BCLK && s.lrclk == audio::PIN_LRCLK && s.din == audio::PIN_DIN);
    assert!(s.amp_sd == audio::PIN_AMP_SD_RESERVED);
};

const _: () = {
    let mut i = 0;
    while i < DISPLAY_PINS.len() {
        // No collision with keys (GP6–GP10, GP11–GP16), wheel (GP17–GP19), UART (GP0, GP1) or
        // sound (GP20–GP22, GP27).
        assert!(!is_taken(DISPLAY_PINS[i]));
        // No two display signals on one pin.
        let mut j = i + 1;
        while j < DISPLAY_PINS.len() {
            assert!(DISPLAY_PINS[i] != DISPLAY_PINS[j]);
            j += 1;
        }
        i += 1;
    }
    // SPI0 SCK and TX pins of the RP2350 (QFN-60, GPIO function 1). embassy-rp also checks this
    // through its `ClkPin<SPI0>` / `MosiPin<SPI0>` bounds.
    assert!(in_list(DISPLAY_SCK, &[2, 6, 18, 22]));
    assert!(in_list(DISPLAY_MOSI, &[3, 7, 19, 23]));
    assert!(SPI_HZ >= 10_000_000 && SPI_HZ <= st7565::SPI_MAX_HZ);
    assert!(PANEL.w_px == 128 && PANEL.h_px == 64);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_are_wiring_md_and_clear_of_keys_wheel_uart_sound() {
        assert_eq!(DISPLAY_PINS, [2, 3, 4, 5, 28]);
        for p in DISPLAY_PINS {
            assert!(!is_taken(p), "GP{p}");
        }
        // GP26 is free: no volume slider (CADR-0157).
        assert!(!is_taken(26));
        for p in (0..=1).chain(6..=22).chain(27..=27) {
            assert!(is_taken(p), "GP{p} should count as taken");
        }
    }

    #[test]
    fn flush_fits_the_two_millisecond_budget_on_the_clock_alone() {
        // WS-FW README, display flush budget: 1,048 bytes per full flush.
        let bits = 1_048u64 * 8;
        let us = bits * 1_000_000 / SPI_HZ as u64;
        assert!(us < 2_000, "{us} us");
    }
}
