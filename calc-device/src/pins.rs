//! The one pin table (docs/CONTRACTS.md §12.4). The firmware and the simulator read it.

/// Matrix rows: GP6..GP10. An idle row is high impedance (released, not driven); a scan pulses
/// one row low at a time (docs/CONTRACTS.md §7.1).
pub const ROW_PINS: [u8; 5] = [6, 7, 8, 9, 10];
/// Matrix columns (inputs, pull-up): GP11..GP16.
pub const COL_PINS: [u8; 6] = [11, 12, 13, 14, 15, 16];
/// Encoder phase A (input, pull-up).
pub const ENC_A: u8 = 17;
/// Encoder phase B (input, pull-up).
pub const ENC_B: u8 = 18;
/// Encoder push switch (input, pull-up, active low).
pub const ENC_SW: u8 = 19;
/// I2C0 SDA / SCL for the SSD1306 (address 0x3C), on the SSD1306 OLED board only.
/// GP4 and GP5 are shared with the SPI0 display pins below (`DISP_A0`, `DISP_CS`): both displays
/// cannot be used at once (docs/CONTRACTS.md §12.4). The FSTN board uses SPI0, not this pair.
/// Removed after WS-FW-2 lands (WS-PL-1).
pub const I2C_SDA: u8 = 4;
pub const I2C_SCL: u8 = 5;
pub const I2C_ADDR: u8 = 0x3C;
/// SPI0 pins for the 128x64 FSTN panel (ST7567-class, 4-wire SPI): the perfboard handheld and
/// every Crowd Supply build (docs/CONTRACTS.md §12.4, WS-PL-1, CADR-0043/0044).
/// GP4 and GP5 are shared with the I2C pair above (`I2C_SDA`, `I2C_SCL`, SSD1306 board): both
/// displays cannot be used at once. The FSTN board uses these; the SSD1306 board uses I2C.
/// Display SCL = SPI0 SCK.
pub const DISP_SCK: u8 = 2;
/// Display SI = SPI0 TX (MOSI).
pub const DISP_TX: u8 = 3;
/// Display A0 (data/command). Shared with `I2C_SDA` (GP4).
pub const DISP_A0: u8 = 4;
/// Display CS1B = SPI0 CSn. Shared with `I2C_SCL` (GP5).
pub const DISP_CS: u8 = 5;
/// Display /RES (reset).
pub const DISP_RES: u8 = 28;
/// UART0 TX / RX.
pub const UART_TX: u8 = 0;
pub const UART_RX: u8 = 1;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keypad::{COLS, ROWS};

    #[test]
    fn table_matches_the_matrix_dimensions() {
        assert_eq!(ROW_PINS.len(), ROWS);
        assert_eq!(COL_PINS.len(), COLS);
    }

    #[test]
    fn no_gpio_is_used_twice() {
        let mut all = alloc::vec::Vec::new();
        all.extend(ROW_PINS);
        all.extend(COL_PINS);
        all.extend([ENC_A, ENC_B, ENC_SW, I2C_SDA, I2C_SCL, UART_TX, UART_RX]);
        // GP4/GP5 are shared by design (I2C vs SPI0 A0/CS), so only the other SPI pins are added.
        all.extend([DISP_SCK, DISP_TX, DISP_RES]);
        for (i, a) in all.iter().enumerate() {
            assert!(!all[i + 1..].contains(a), "GP{a} used twice");
        }
        // The shared pair is the only overlap: if A0 or CS moves, it must not land on another pin.
        assert_eq!((DISP_A0, DISP_CS), (I2C_SDA, I2C_SCL));
    }

    #[test]
    fn rows_then_cols_then_encoder_are_contiguous() {
        assert_eq!((ROW_PINS[0], COL_PINS[0], ENC_A), (6, 11, 17));
        assert_eq!((ROW_PINS[4], COL_PINS[5], ENC_SW), (10, 16, 19));
    }
}
