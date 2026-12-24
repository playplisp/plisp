//! calc-sim: desktop (and later wasm) calculator simulator. Contract: docs/CONTRACTS.md §7.5.
pub mod app;
/// Sound: the backend interface and desktop output (CONTRACTS §19, SND1-T9).
pub mod audio;
pub mod native_wasm;
/// Web sound: the AudioWorklet backend (CONTRACTS §19, SND1-T10).
#[cfg(target_arch = "wasm32")]
pub mod audio_web;
/// The baked built-in Clojure apps (CADR-0066; the home cartridges, CADR-0092).
pub mod builtin_apps;
/// Books for the Reader app: the sample and the files of a converted book (PLI-360).
pub mod book;
pub mod embed;
/// The embed's wasm glue: the `message` listener and `postMessage` (EMB1-T2).
#[cfg(target_arch = "wasm32")]
pub mod embed_web;
/// The flat simulator's geometry, from the shell (`hw/enclosure/board3d.json`).
pub mod face;
pub mod fb;
pub mod fonts;
pub mod panel;
pub mod power;
/// The site's themes (GRW1-T2), generated from `web/public/themes.css`.
pub mod theme;

pub use app::CalcSimApp;
