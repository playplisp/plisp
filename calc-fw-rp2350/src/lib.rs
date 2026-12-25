//! Target-independent parts of the RP2350 firmware, so they can be unit-tested on the host:
//! `cargo test -p calc-fw-rp2350 --lib` (the embassy/cortex-m dependencies are only pulled in for
//! `target_os = "none"`, see Cargo.toml). The firmware binary is `main.rs`.
#![cfg_attr(not(test), no_std)]

#[cfg(all(target_os = "none", feature = "rp235xa", feature = "rp235xb"))]
compile_error!("one chip package only: add --no-default-features to build with rp235xb");
#[cfg(all(target_os = "none", not(any(feature = "rp235xa", feature = "rp235xb"))))]
compile_error!("no chip package: enable the feature rp235xa or rp235xb");
#[cfg(all(target_os = "none", feature = "board-pb1", feature = "board-frankenplisp"))]
compile_error!("one board only: board-pb1 and board-frankenplisp exclude each other");
// True sleep drives GP6 to GP10, and GP9 is the FRANKENPLISP panel's DISP.
#[cfg(all(feature = "true-sleep", feature = "board-frankenplisp"))]
compile_error!("true-sleep does not work with board-frankenplisp (it drives GP9, the panel's DISP)");

/// Sound: PIO I2S and the engine on core 1 (CONTRACTS §19.13, SND1-T12). Builds on the host too;
/// the PIO and DMA parts inside it are `#[cfg(target_os = "none")]`.
pub mod audio;
/// The board profiles (CADR-0053, crate `calc-board`). WS-FW-1 adds the display profiles.
pub use calc_board as board;
pub mod cancel;
pub mod framebuf;
/// The FRANKENPLISP board's screen: the shell on the Sharp panel (feature `board-frankenplisp`).
/// Built without the feature too, so the host tests always run it.
pub mod frankenplisp;
#[cfg(test)]
mod fuzz;
pub mod gestures;
/// The frankenp'lisp's hand-wired keys (feature `board-frankenplisp`; the host tests always run it).
pub mod deck;
/// Who has the screen of the demo image: the demo, the key test or the person at the keys (feature `demo-reel`).
#[cfg(feature = "demo-reel")]
pub mod front;
/// When the demo image makes sound (feature `demo-reel`).
#[cfg(feature = "demo-reel")]
pub mod mute;
/// The demo reel (feature `demo-reel`): random apps play themselves.
#[cfg(feature = "demo-reel")]
pub mod reel;
/// The key test picture of the demo image (feature `demo-reel`).
#[cfg(feature = "demo-reel")]
pub mod keytest;
/// The owner pads: operations and argument checks (CADR-0137).
pub mod io;
/// The owner pads on the RP2350B.
#[cfg(all(target_os = "none", feature = "rp235xb"))]
pub mod io_hw;
/// Sharp LS027B7DH01A memory LCD driver, 400 × 240, showing the 200 × 120 logical screen at 2 ×
/// (WS-FW-5 (a), SCR1-T8); no board uses it yet.
pub mod ls027;
/// The store of record, on littlefs2 (CADR-0040). On the host it needs the feature (libclang).
#[cfg(any(feature = "store1-littlefs", target_os = "none"))]
pub mod lstore;
pub mod mpu_table;
/// The display test image (feature `panel-test`, PANEL-TEST.md); pure drawing.
pub mod panel_test;
/// The perfboard handheld P-CALC-PB1: display pins, panel, SPI clock (feature `board-pb1`).
pub mod pb1;
#[cfg(any(test, feature = "fw1-savestorm"))]
pub mod savestorm;
/// True sleep while the device is off.
pub mod sleep;
/// Key matrix rows: driven only while selected, released otherwise (WS-FW-4).
pub mod rowpin;
/// ST7565R display driver over 4-wire SPI (WS-FW-2).
pub mod st7565;
pub mod store;
/// TI TCA8418 key-scan chip (WS-FW-6 item 5; feature `board-pb1-two-wheels`).
pub mod tca8418;
/// BM8563 clock chip (CADR-0132); no board uses it yet.
pub mod bm8563;
