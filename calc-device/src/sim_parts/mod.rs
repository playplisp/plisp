//! Add-on parts on the simulated calculator's I2C bus (PART1-T0; `docs/design/sim-parts.md` §7.2,
//! CADR-0306). An app talks to a part with the same `[:io/i2c tag addr bytes n]` effect it uses on
//! the calculator (CADR-0137), so one p'lisp driver serves the simulator and the hardware. The sim
//! models the chip's registers, never a sim-only API.
//!
//! **Frozen by PART1-T0.** The trait [`SimPart`], the types [`PartInput`] and [`PartView`], [`Bus`]
//! and the registry's [`PartInfo`] are the seam between the lanes: PART1-BUS and PART1-DISP fill in
//! the part files, PART1-TRAY and PART1-PHONE call [`Bus`] through `crate::sim::SharedServices`.
//! Change them only by a contract request to WS-PL (`docs/integration-contracts/cl-pl-contract.md`).
//!
//! **Files and owners.** One file per part type, so two lanes never edit one file:
//!
//! | File | Lane | What |
//! |---|---|---|
//! | `register.rs` | PART1-BUS | The generic register-file part, driven by a spec file (`calc-device/parts/<id>.edn`) |
//! | `sht40.rs` | PART1-BUS | SHT40 temperature and humidity (command style) |
//! | `ssd1306.rs`, `as1115.rs`, `seesaw.rs`, `scd40.rs` | PART1-DISP | Displays, the LED petal, seesaw, the CO₂ stoplight |
//! | `registry.rs` | PART1-T0 (frozen list) | Every part id, its spec file and its constructor |
//!
//! Until a lane lands, its parts are [`Stub`]s: they plug in and show on the tray, and they do not
//! acknowledge on the bus, as an unpowered chip would.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use calc_core::services::IoError;

pub mod as1115;
pub mod register;
pub mod registry;
pub mod scd40;
pub mod seesaw;
pub mod sht40;
pub mod ssd1306;

pub use registry::{PartInfo, PARTS};

/// SAO pin 5 (`GPIO1`), the calc board's GPIO 36 (`docs/design/sim-parts.md` §2).
pub const SAO_GPIO1: u8 = 36;
/// SAO pin 6 (`GPIO2`), the calc board's GPIO 37.
pub const SAO_GPIO2: u8 = 37;

/// One simulated chip on the bus.
///
/// Rules every part keeps (the lanes' tests check them):
/// - `xfer` is one `[:io/i2c]` transaction: write `out`, then read `read.len()` bytes into `read`.
///   Either may be empty. A part that would not acknowledge on hardware returns `Err(IoError::NoAck)`
///   and leaves `read` as it found it.
/// - The bus has already checked the length (at most `IO_MAX_TRANSFER` bytes in all, CADR-0137).
/// - `now_ms` is device time. The bus ticks only when an app does I/O (`SharedServices::io`), so a
///   part that must change with no bus traffic (a fade, a held button) works out what happened from
///   the time passed at its next `tick` or `xfer`, never from a count of ticks.
///   Conversions, data-ready bits and fades follow it, never wall time,
///   so tests are deterministic.
/// - `input` state (the world: motion, light, a pressed button) survives an app's `IoOp::Reset`;
///   the chip's registers do not (TB-21-F3). The bus calls `reset` for the chip part.
pub trait SimPart {
    /// The part's id, as in the registry and the spec file (`"lis3dh"`).
    fn id(&self) -> &'static str;
    /// Its 7-bit address, after any jumper.
    fn addr(&self) -> u8;
    /// One I2C transaction.
    fn xfer(&mut self, out: &[u8], read: &mut [u8], now_ms: u64) -> Result<(), IoError>;
    /// Device time moved on.
    fn tick(&mut self, _now_ms: u64) {}
    /// Something in the world changed: tray controls, the phone's motion, the camera's light.
    fn input(&mut self, _ev: &PartInput) {}
    /// The chip lost power or the app ended (`IoOp::Reset`): registers to their reset values. The
    /// world the part senses (its last `input`) stays.
    fn reset(&mut self) {}
    /// What the part's card on the tray draws.
    fn view(&self) -> PartView;
    /// The level the part drives on an SAO GPIO pin ([`SAO_GPIO1`], [`SAO_GPIO2`]), if it drives it.
    fn pin_out(&self, _pin: u8) -> Option<bool> {
        None
    }
    /// The badge drives an SAO GPIO pin.
    fn pin_in(&mut self, _pin: u8, _high: bool) {}
}

/// A change in the world a part senses. Units are the world's, never the chip's: each part
/// converts to its own range and clips as the real chip does (`docs/design/sim-parts.md` §7.3).
/// Board axes: X right, Y up the screen, Z out of the screen.
#[derive(Debug, Clone, PartialEq)]
pub enum PartInput {
    /// Acceleration in m/s², gravity included, and rotation in degrees a second (`None`: no gyro).
    Motion {
        accel: [f32; 3],
        gyro: Option<[f32; 3]>,
    },
    /// Light on the sensor, each 0.0 to 1.0 (the camera's centre patch, or the tray).
    Light { r: f32, g: f32, b: f32, clear: f32 },
    /// The room, from the tray's sliders. `None`: unchanged.
    Room {
        temp_c: Option<f32>,
        rh: Option<f32>,
        co2_ppm: Option<f32>,
    },
    /// A button on the part at `addr` (`index` 0 for a part with one) goes down or up.
    Button { addr: u8, index: u8, down: bool },
    /// The stick on the part at `addr`, each axis -1.0 to 1.0.
    Stick { addr: u8, x: f32, y: f32 },
    /// The knob on the part at `addr` turns, + clockwise.
    Turn { addr: u8, detents: i32 },
}

/// What a part's card on the tray draws (PART1-TRAY draws it; the part only describes it).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PartView {
    /// Nothing beyond the part's name and address.
    #[default]
    Blank,
    /// Labelled values, in order (`[("x", "12 mg"), …]`).
    Readout(Vec<(&'static str, String)>),
    /// A one-bit picture: `(w + 7) / 8` bytes a row, most significant bit first, set = lit.
    Mono { w: u16, h: u16, bits: Vec<u8> },
    /// RGB LEDs in their wiring order.
    Leds(Vec<[u8; 3]>),
}

/// A part that is registered but not modelled yet: it shows on the tray and never acknowledges.
pub struct Stub {
    id: &'static str,
    addr: u8,
}

impl Stub {
    pub fn boxed(id: &'static str, addr: u8) -> Box<dyn SimPart> {
        Box::new(Stub { id, addr })
    }
}

impl SimPart for Stub {
    fn id(&self) -> &'static str {
        self.id
    }
    fn addr(&self) -> u8 {
        self.addr
    }
    fn xfer(&mut self, _out: &[u8], _read: &mut [u8], _now_ms: u64) -> Result<(), IoError> {
        Err(IoError::NoAck)
    }
    fn view(&self) -> PartView {
        PartView::Readout(vec![("model", "not built yet".to_string())])
    }
}

/// Why a part could not be plugged in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlugError {
    /// No part with that id in [`PARTS`].
    Unknown,
    /// The part cannot take that address (not its default or one of its jumper addresses).
    BadAddr { allowed: Vec<u8> },
    /// Another part already answers there; the tray shows the clash (`sim-parts.md` §6).
    Clash { addr: u8, with: &'static str },
}

/// The parts plugged into the simulated calculator, in the order they were plugged.
#[derive(Default)]
pub struct Bus {
    parts: Vec<Box<dyn SimPart>>,
    now_ms: u64,
}

impl core::fmt::Debug for Bus {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list()
            .entries(self.parts.iter().map(|p| (p.id(), p.addr())))
            .finish()
    }
}

impl Bus {
    /// Plug part `id` in at `addr` (`None`: its default address). Returns the address it took.
    pub fn plug(&mut self, id: &str, addr: Option<u8>) -> Result<u8, PlugError> {
        let info = registry::find(id).ok_or(PlugError::Unknown)?;
        let addr = addr.unwrap_or(info.addr);
        if addr != info.addr && !info.alt_addr.contains(&addr) {
            let mut allowed = vec![info.addr];
            allowed.extend_from_slice(info.alt_addr);
            return Err(PlugError::BadAddr { allowed });
        }
        if let Some(p) = self.at(addr) {
            return Err(PlugError::Clash { addr, with: p.id() });
        }
        self.parts.push((info.make)(info, addr));
        Ok(addr)
    }

    /// Unplug the part at `addr`. False if none was there.
    pub fn unplug(&mut self, addr: u8) -> bool {
        let n = self.parts.len();
        self.parts.retain(|p| p.addr() != addr);
        self.parts.len() != n
    }

    /// The part at `addr`, if any.
    pub fn at(&self, addr: u8) -> Option<&dyn SimPart> {
        self.parts.iter().find(|p| p.addr() == addr).map(|p| &**p)
    }

    /// Every plugged part: id, address and what its card draws.
    pub fn views(&self) -> Vec<(&'static str, u8, PartView)> {
        self.parts
            .iter()
            .map(|p| (p.id(), p.addr(), p.view()))
            .collect()
    }

    /// One transaction to `addr`: `Err(NoAck)` when no part answers there.
    pub fn xfer(&mut self, addr: u8, out: &[u8], read: &mut [u8]) -> Result<(), IoError> {
        let now = self.now_ms;
        match self.parts.iter_mut().find(|p| p.addr() == addr) {
            Some(p) => p.xfer(out, read, now),
            None => Err(IoError::NoAck),
        }
    }

    /// Device time is now `now_ms`.
    pub fn tick(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
        for p in &mut self.parts {
            p.tick(now_ms);
        }
    }

    /// The world changed: every part hears it, and takes what it senses.
    pub fn input(&mut self, ev: &PartInput) {
        for p in &mut self.parts {
            p.input(ev);
        }
    }

    /// The app ended (`IoOp::Reset`): each chip to its reset values; parts stay plugged.
    pub fn reset(&mut self) {
        for p in &mut self.parts {
            p.reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_bus_does_not_acknowledge() {
        let mut bus = Bus::default();
        assert_eq!(bus.xfer(0x18, &[0x0F], &mut [0]), Err(IoError::NoAck));
    }

    #[test]
    fn plug_takes_the_default_address_and_refuses_a_clash_or_a_wrong_one() {
        let mut bus = Bus::default();
        assert_eq!(bus.plug("lis3dh", None), Ok(0x18));
        assert_eq!(
            bus.plug("lis3dh", None),
            Err(PlugError::Clash {
                addr: 0x18,
                with: "lis3dh"
            })
        );
        assert_eq!(bus.plug("lis3dh", Some(0x19)), Ok(0x19));
        assert!(matches!(
            bus.plug("lis3dh", Some(0x20)),
            Err(PlugError::BadAddr { .. })
        ));
        assert_eq!(bus.plug("no-such-part", None), Err(PlugError::Unknown));
        assert_eq!(bus.views().len(), 2);
        assert!(bus.unplug(0x18));
        assert!(!bus.unplug(0x18));
        assert!(bus.at(0x19).is_some());
    }

    #[test]
    fn every_registered_part_plugs_in_at_its_default_address() {
        for info in PARTS {
            let mut bus = Bus::default();
            assert_eq!(bus.plug(info.id, None), Ok(info.addr), "{}", info.id);
            let p = bus.at(info.addr).unwrap();
            assert_eq!((p.id(), p.addr()), (info.id, info.addr));
            for &alt in info.alt_addr {
                assert_eq!(
                    bus.plug(info.id, Some(alt)),
                    Ok(alt),
                    "{} at {alt:#x}",
                    info.id
                );
            }
        }
    }
}
