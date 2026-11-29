//! The simulated battery behind `Services::power()` (CONTRACTS §7.5, §16.1).
//!
//! Pure model, no UI: `CalcSimApp` ticks it with the device clock and hands `state()` to the
//! `SimDevice`. Rates: unplugged drain -1 % / 30 s (not while the sim is off); plugged and
//! charging +1 % / 6 s, or +1 % / 100 ms with fast charge; charging stops at 100 % (then the
//! state is "full": plugged, not charging).
use calc_core::services::PowerState;

/// Normal charge: one percent per this many ms.
pub const CHARGE_MS_PER_PCT: u64 = 6_000;
/// Fast charge: one percent per this many ms.
pub const FAST_CHARGE_MS_PER_PCT: u64 = 100;
/// Drain while unplugged and on: one percent per this many ms.
pub const DRAIN_MS_PER_PCT: u64 = 30_000;
/// Level at the start of a fresh sim.
pub const DEFAULT_LEVEL: u8 = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    level: u8,
    plugged: bool,
    fast: bool,
    /// Milliseconds toward the next whole percent.
    acc_ms: u64,
}

impl Default for Battery {
    fn default() -> Self {
        Battery {
            level: DEFAULT_LEVEL,
            plugged: false,
            fast: false,
            acc_ms: 0,
        }
    }
}

impl Battery {
    pub fn new(level: u8, plugged: bool) -> Self {
        Battery {
            level: level.min(100),
            plugged,
            ..Battery::default()
        }
    }

    pub fn level(&self) -> u8 {
        self.level
    }
    pub fn plugged(&self) -> bool {
        self.plugged
    }
    pub fn fast(&self) -> bool {
        self.fast
    }
    /// Plugged and below 100 %.
    pub fn charging(&self) -> bool {
        self.plugged && self.level < 100
    }

    /// What the device reports through `Services::power()`.
    pub fn state(&self) -> PowerState {
        PowerState {
            level_pct: self.level,
            plugged: self.plugged,
            charging: self.charging(),
        }
    }

    pub fn set_plugged(&mut self, plugged: bool) {
        if self.plugged != plugged {
            self.plugged = plugged;
            self.acc_ms = 0;
        }
    }
    pub fn toggle_plugged(&mut self) {
        self.set_plugged(!self.plugged);
    }
    pub fn set_level(&mut self, level: u8) {
        self.level = level.min(100);
        self.acc_ms = 0;
    }
    pub fn set_fast(&mut self, fast: bool) {
        self.fast = fast;
    }

    /// Advance `dt_ms` of device time. `off`: the sim is switched off (no drain).
    pub fn tick(&mut self, dt_ms: u64, off: bool) {
        if self.plugged {
            if self.level >= 100 {
                self.acc_ms = 0;
                return;
            }
            let per = if self.fast {
                FAST_CHARGE_MS_PER_PCT
            } else {
                CHARGE_MS_PER_PCT
            };
            self.acc_ms += dt_ms;
            let n = (self.acc_ms / per).min(u64::from(100 - self.level));
            self.acc_ms -= (self.acc_ms / per) * per;
            self.level += n as u8;
            if self.level >= 100 {
                self.acc_ms = 0;
            }
        } else if !off && self.level > 0 {
            self.acc_ms += dt_ms;
            let n = (self.acc_ms / DRAIN_MS_PER_PCT).min(u64::from(self.level));
            self.acc_ms %= DRAIN_MS_PER_PCT;
            self.level -= n as u8;
            if self.level == 0 {
                self.acc_ms = 0;
            }
        }
    }

    /// `level,plugged` for browser storage.
    pub fn encode(&self) -> String {
        format!("{},{}", self.level, u8::from(self.plugged))
    }

    /// Inverse of `encode`; `None` on anything malformed.
    pub fn decode(s: &str) -> Option<Battery> {
        let (l, p) = s.trim().split_once(',')?;
        let level: u8 = l.parse().ok()?;
        if level > 100 {
            return None;
        }
        let plugged = match p {
            "0" => false,
            "1" => true,
            _ => return None,
        };
        Some(Battery::new(level, plugged))
    }
}

/// Browser persistence of the battery (`localStorage` key `calc-sim.battery`); no-ops natively.
#[cfg(target_arch = "wasm32")]
pub mod persist {
    use super::Battery;
    const KEY: &str = "calc-sim.battery";
    fn storage() -> Option<web_sys::Storage> {
        web_sys::window()?.local_storage().ok()?
    }
    pub fn load() -> Option<Battery> {
        Battery::decode(&storage()?.get_item(KEY).ok()??)
    }
    pub fn save(b: &Battery) {
        if let Some(st) = storage() {
            let _ = st.set_item(KEY, &b.encode());
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub mod persist {
    use super::Battery;
    pub fn load() -> Option<Battery> {
        None
    }
    // Test hook: how many times this thread asked to write the battery.
    #[cfg(test)]
    thread_local! {
        pub static WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    pub fn save(_b: &Battery) {
        #[cfg(test)]
        WRITES.with(|w| w.set(w.get() + 1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_unplugged_eighty() {
        let b = Battery::default();
        assert_eq!(
            b.state(),
            PowerState {
                level_pct: 80,
                plugged: false,
                charging: false
            }
        );
    }

    #[test]
    fn drains_slowly_and_not_while_off() {
        let mut b = Battery::default();
        b.tick(29_999, false);
        assert_eq!(b.level(), 80);
        b.tick(1, false);
        assert_eq!(b.level(), 79);
        b.tick(300_000, true);
        assert_eq!(b.level(), 79, "off: no drain");
        b.set_level(0);
        b.tick(100_000, false);
        assert_eq!(b.level(), 0);
    }

    #[test]
    fn charges_at_both_speeds_and_stops_at_full() {
        let mut b = Battery::new(50, true);
        assert!(b.charging());
        b.tick(6_000, false);
        assert_eq!(b.level(), 51);
        b.set_fast(true);
        b.tick(1_000, false);
        assert_eq!(b.level(), 61);
        b.tick(60_000, false);
        let s = b.state();
        assert_eq!(s.level_pct, 100);
        assert!(!s.charging && s.plugged && s.is_full());
    }

    #[test]
    fn plugging_a_full_battery_is_full_at_once() {
        let mut b = Battery::new(100, false);
        b.set_plugged(true);
        assert!(b.state().is_full());
    }

    #[test]
    fn encode_round_trips_and_rejects_junk() {
        let b = Battery::new(37, true);
        assert_eq!(Battery::decode(&b.encode()), Some(b));
        assert_eq!(Battery::decode("101,0"), None);
        assert_eq!(Battery::decode("5,2"), None);
        assert_eq!(Battery::decode("x"), None);
    }
}
