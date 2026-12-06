//! calc-device: board-independent device logic — keypad matrix scan + debounce, rotary encoder,
//! pin map, screen render. Contract: docs/CONTRACTS.md §7 and §12. `sim` is the shared simulated
//! device (matrix + encoder pins) used by H3b and calc-sim.
#![no_std]

extern crate alloc;

pub mod board;
pub mod boot_art;
mod boot_art_200;
pub mod calc_app;
pub mod encoder;
pub mod glyphs;
pub mod keypad;
pub mod pins;
pub mod recognizer;
pub mod screen;
pub mod shell_text;
pub mod sim;
pub mod sim_io;
pub mod sim_parts;

pub use board::display_caps;
pub use encoder::Encoder;
pub use keypad::{
    COLS, DEBOUNCE_SCANS, KEYMAP, Keypad, ROWS, SCAN_PERIOD_MS, press_input, release_input,
};
pub use recognizer::{WheelPair, WheelRecognizer, corrected};
pub use screen::{
    BATTERY_GLYPH_X, CalcLayout, DOUBLE_HEIGHT_BELOW_PITCH_UM, DeviceStatus, DisplayCaps,
    MAX_APP_NAME_COLS, TALL_MIN_HEIGHT, calc_layout, render, render_caps, render_shell_status,
    render_shell_status_caps, screen_text,
};
pub use shell_text::shell_screen_text;
