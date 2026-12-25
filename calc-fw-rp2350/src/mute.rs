//! When the demo image makes sound (feature `demo-reel`): only for the person at the keys, and only while the saved
//! `sound` preference is on (CADR-0157). The demo that plays by itself is quiet.
//!
//! SHIFT and 0 change the preference in every app (CADR-0136). 0 held while the board starts turns sound off, for a
//! board that nobody can reach a menu on.
use crate::deck::{CONTACTS, Closed, key};
use crate::front::Mode;
use calc_core::Key;
use calc_core::prefs::{sound_from_pref, volume_from_pref};
use calc_core::services::Services;
use calc_core::shell::Shell;
use calc_core::view::{PREF_SOUND, PREF_VOLUME};
use calc_device::{press_input, release_input};

/// The engine's gain at the default volume, 7. the maintainer chose it on the board: 65 on the scale of
/// `(chip/song text vol)`, where 69 is full gain (`ports/rp2350/src/music.rs`).
const GAIN_7: u32 = 65 * FULL / 69;
const FULL: u32 = 0x8000;

/// The saved `sound` preference.
pub fn sound_on(svc: &mut dyn Services) -> bool {
    sound_from_pref(svc.pref_get(PREF_SOUND))
}

/// The engine's gain now; 0 = the amp is off, as it is while the device is `off`.
pub fn gain(mode: Mode, off: bool, svc: &mut dyn Services) -> u16 {
    if off || mode != Mode::Hand || !sound_on(svc) {
        return 0;
    }
    let gain = match volume_from_pref(svc.pref_get(PREF_VOLUME)) {
        v @ ..=7 => GAIN_7 * v / 7,
        v => GAIN_7 + (FULL - GAIN_7) * (v.min(10) - 7) / 3,
    };
    gain as u16
}

/// SHIFT and 0, as a person would press them.
pub fn toggle(shell: &mut Shell, svc: &mut dyn Services) {
    if shell.is_off() {
        // A key would only turn the device on.
        let on = sound_on(svc);
        return svc.pref_set(PREF_SOUND, u32::from(!on));
    }
    let zero = Key::Digit(0);
    let presses = [
        Some(press_input(Key::Shift)),
        Some(press_input(zero)),
        release_input(zero),
        release_input(Key::Shift),
    ];
    for input in presses.into_iter().flatten() {
        shell.input(input, svc);
    }
}

/// Sound off, whatever it was, with the "Muted" note on the screen.
pub fn mute(shell: &mut Shell, svc: &mut dyn Services) {
    if !sound_on(svc) {
        toggle(shell, svc);
    }
    toggle(shell, svc);
}

/// 0 must be closed this soon after the first look at the keys.
const LOOK_MS: u64 = 500;
/// It must stay closed until this long after the first look, so that a tap is not a mute.
pub const HOLD_MS: u64 = 1_000;
/// A 0 that has not opened by then is a bad joint, not a finger.
pub const STUCK_MS: u64 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Look,
    Held,
    Done,
}

/// 0 held at the start. Until it opens, nothing else hears of it.
#[derive(Clone, Debug)]
pub struct StartHold {
    phase: Phase,
    from: Option<u64>,
    /// The press of 0 was kept back, so its release is too.
    kept: bool,
    mute: bool,
}

impl Default for StartHold {
    fn default() -> Self {
        StartHold { phase: Phase::Look, from: None, kept: false, mute: false }
    }
}

fn zero() -> Closed {
    (0..CONTACTS).filter(|n| key(*n) == Some(Key::Digit(0))).fold(0, |a, n| a | 1 << n)
}

impl StartHold {
    fn age(&mut self, now_ms: u64) -> u64 {
        let age = now_ms - *self.from.get_or_insert(now_ms);
        if self.phase == Phase::Look && age > LOOK_MS {
            self.phase = Phase::Done;
        }
        age
    }

    /// The contacts closed now and since the last call, without a 0 that is held from the start.
    pub fn contacts(&mut self, now_ms: u64, now: Closed, closed: Closed) -> (Closed, Closed) {
        let age = self.age(now_ms);
        let zero = zero();
        if self.phase == Phase::Look && (now | closed) & zero != 0 {
            self.phase = Phase::Held;
        }
        if self.phase != Phase::Held {
            return (now, closed);
        }
        if (now | closed) & !zero != 0 || age > STUCK_MS {
            self.phase = Phase::Done;
            return (now, closed | now & zero);
        }
        if now & zero == 0 {
            self.phase = Phase::Done;
            self.mute = age >= HOLD_MS;
        }
        (0, 0)
    }

    /// True when a key event belongs to that 0.
    pub fn keeps(&mut self, now_ms: u64, key: Key, down: bool) -> bool {
        self.age(now_ms);
        if key != Key::Digit(0) {
            return false;
        }
        if !down {
            return core::mem::take(&mut self.kept);
        }
        self.kept = self.phase != Phase::Done;
        self.kept
    }

    /// Once, when a 0 held from the start has opened.
    pub fn take_mute(&mut self) -> bool {
        core::mem::take(&mut self.mute)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use calc_core::services::MemoryServices;

    fn at(mode: Mode, sound: Option<u32>, volume: Option<u32>) -> u16 {
        let mut svc = MemoryServices::default();
        for (k, v) in [(PREF_SOUND, sound), (PREF_VOLUME, volume)] {
            if let Some(v) = v {
                svc.pref_set(k, v);
            }
        }
        gain(mode, false, &mut svc)
    }

    #[test]
    fn only_a_person_with_sound_on_hears_it() {
        assert_eq!(at(Mode::Hand, None, None), GAIN_7 as u16);
        assert_eq!(at(Mode::Hand, Some(0), None), 0);
        for mode in [Mode::Demo, Mode::Test] {
            assert_eq!(at(mode, Some(1), Some(10)), 0);
        }
    }

    #[test]
    fn each_volume_is_louder_than_the_last() {
        let all: std::vec::Vec<u16> = (1..=10).map(|v| at(Mode::Hand, None, Some(v))).collect();
        assert!(all[0] > 0 && all.windows(2).all(|w| w[0] < w[1]), "{all:?}");
        assert_eq!(u32::from(all[9]), FULL);
    }
}
