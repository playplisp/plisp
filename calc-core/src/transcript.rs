//! Transcript steps: key notation plus wheel gestures (§15.7, §15.9 rule 10).
//!
//! `parse_notation` (editor.rs) keeps returning bare `Input`s for the Editor. A transcript that
//! drives the `Shell` uses `parse_steps`: every token of `parse_notation`, plus
//!
//! | Token | Step |
//! |---|---|
//! | `CLICK` / `DCLICK` | `Gesture::Click` / `Gesture::DoubleClick` |
//! | `LONG` | `Gesture::LongPress` (opens or closes the menu) |
//! | `TURN+n` / `TURN-n` | `Gesture::Turn(n)`, `n` never 0 (positive = toward the top of the device) |
//! | `RELEASE`, `RELEASE+n`, `RELEASE-n` | `PressEnd`, then `LongPressRelease { turned }` (the fast path: `LONG TURN-1 RELEASE-1`) |
//! | `L:<token>` / `R:<token>` | any wheel token above, or `CW` / `CCW` / `PRESS` (with their counts), on that wheel (CADR-0106): `L:CW2`, `R:CLICK` |
//! | `WAIT<ms>` | `Wait(ms)`: simulated time passes (hosts with a simulated clock only) |
//!
//! §16 tokens: `PLUG` (USB in, charging), `UNPLUG`, `BATTERY<n>` (level `n` percent, 0..=100),
//! `FULL` (plugged, charge done, level 100) and `BOOT` (cold power-on). `BOOT` goes to
//! `Shell::boot`; the other four describe the target's power state: the host applies them to its
//! `Services::power` source with `Step::power_after` (the shell ignores them) and ticks the shell,
//! which then sees the change. A change is confirmed after `POWER_DEBOUNCE_MS`, so a transcript
//! needs a `WAIT` (>= 600) after one to see the animation. The first power fact of a run is the
//! baseline (no animation): hosts therefore install a baseline and tick once before the first
//! power step when the source reports none (`Step::power_baseline`).
//!
//! `CW`, `CCW` and `PRESS` stay `Input::Encoder`; `Shell::input` maps them to `Turn(±1)` and `Click`
//! (`PRESS` is an alias of `CLICK`).
use crate::editor::parse_notation;
use crate::keys::{EncoderEvent, Input};
use crate::services::PowerState;
use crate::wheel::{Gesture, Side};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Input(Input),
    /// A gesture of one wheel (`L:` / `R:`; a bare token is the right wheel).
    Gesture(Gesture, Side),
    /// Let this many simulated milliseconds pass.
    Wait(u64),
    /// USB power comes in and the battery charges (level unchanged).
    Plug,
    /// USB power goes away.
    Unplug,
    /// The battery level is now this many percent (0..=100).
    Battery(u8),
    /// Plugged, the charge is done, level 100.
    Full,
    /// Cold power-on: the boot animation (`Shell::boot`).
    Boot,
}

/// The level a transcript starts from when the target reports no power state.
pub const DEFAULT_LEVEL_PCT: u8 = 50;

impl Step {
    /// Whether this step changes the target's power state (the host applies it).
    pub fn is_power(&self) -> bool {
        matches!(
            self,
            Step::Plug | Step::Unplug | Step::Battery(_) | Step::Full
        )
    }

    /// The baseline a host installs (and ticks the shell once on) before the first power step when
    /// its source reports `None`: unplugged at `DEFAULT_LEVEL_PCT`.
    pub const fn power_baseline() -> PowerState {
        PowerState {
            level_pct: DEFAULT_LEVEL_PCT,
            plugged: false,
            charging: false,
        }
    }

    /// The power state after this step, given the state before it. `None` for a step that is not
    /// a power step.
    pub fn power_after(&self, cur: PowerState) -> Option<PowerState> {
        Some(match *self {
            Step::Plug => PowerState {
                plugged: true,
                charging: true,
                ..cur
            },
            Step::Unplug => PowerState {
                plugged: false,
                charging: false,
                ..cur
            },
            Step::Battery(n) => PowerState {
                level_pct: n,
                ..cur
            },
            Step::Full => PowerState {
                level_pct: 100,
                plugged: true,
                charging: false,
            },
            _ => return None,
        })
    }
}

fn signed(t: &str, rest: &str) -> Result<i16, String> {
    match rest.parse::<i16>() {
        Ok(n) if rest.starts_with(['+', '-']) => Ok(n),
        _ => Err(format!("unknown key notation {t:?}")),
    }
}

/// A wheel token of a named wheel as that wheel's gestures; `CW`, `CCW` and `PRESS` are the gestures
/// `Shell::input` makes of the legacy encoder inputs. `None` for any other token.
fn sided(tok: &str, side: Side) -> Option<Vec<Step>> {
    let steps = parse_steps(tok).ok().filter(|s| !s.is_empty())?;
    steps
        .into_iter()
        .map(|s| {
            let g = match s {
                Step::Gesture(g, _) if !tok.contains(':') => g,
                Step::Input(Input::Encoder(EncoderEvent::Cw)) => Gesture::Turn(-1),
                Step::Input(Input::Encoder(EncoderEvent::Ccw)) => Gesture::Turn(1),
                Step::Input(Input::Encoder(EncoderEvent::Press)) => Gesture::Click,
                _ => return None,
            };
            Some(Step::Gesture(g, side))
        })
        .collect()
}

pub fn parse_steps(s: &str) -> Result<Vec<Step>, String> {
    let mut out = Vec::new();
    'tokens: for tok in s.split_whitespace() {
        // `L:` / `R:` name the wheel; a bare token stays the right wheel (CADR-0106).
        for (prefix, side) in [("L:", Side::Left), ("R:", Side::Right)] {
            if let Some(t) = tok.strip_prefix(prefix) {
                out.extend(sided(t, side).ok_or_else(|| format!("{tok:?}: not a wheel token"))?);
                continue 'tokens;
            }
        }
        let g = |x| Step::Gesture(x, Side::Right);
        match tok {
            "CLICK" => out.push(g(Gesture::Click)),
            "DCLICK" => out.push(g(Gesture::DoubleClick)),
            "LONG" => out.push(g(Gesture::LongPress)),
            "PLUG" => out.push(Step::Plug),
            "UNPLUG" => out.push(Step::Unplug),
            "FULL" => out.push(Step::Full),
            "BOOT" => out.push(Step::Boot),
            "RELEASE" => {
                out.push(g(Gesture::PressEnd));
                out.push(g(Gesture::LongPressRelease { turned: 0 }));
            }
            _ => {
                if let Some(rest) = tok.strip_prefix("TURN") {
                    match signed(tok, rest)? {
                        0 => return Err(format!("{tok:?}: a turn is never 0")),
                        n => out.push(g(Gesture::Turn(n))),
                    }
                } else if let Some(rest) = tok.strip_prefix("RELEASE") {
                    let n = signed(tok, rest)?;
                    out.push(g(Gesture::PressEnd));
                    out.push(g(Gesture::LongPressRelease { turned: n }));
                } else if let Some(rest) = tok.strip_prefix("BATTERY") {
                    match rest.parse::<u8>() {
                        Ok(n) if n <= 100 && rest.bytes().all(|b| b.is_ascii_digit()) => {
                            out.push(Step::Battery(n))
                        }
                        _ => return Err(format!("unknown key notation {tok:?}")),
                    }
                } else if let Some(rest) = tok.strip_prefix("WAIT") {
                    match rest.parse::<u64>() {
                        Ok(ms) => out.push(Step::Wait(ms)),
                        Err(_) => return Err(format!("unknown key notation {tok:?}")),
                    }
                } else {
                    out.extend(parse_notation(tok)?.into_iter().map(Step::Input));
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_tokens_parse() {
        assert_eq!(
            parse_steps("PLUG UNPLUG FULL BOOT BATTERY0 BATTERY7 BATTERY100").unwrap(),
            [
                Step::Plug,
                Step::Unplug,
                Step::Full,
                Step::Boot,
                Step::Battery(0),
                Step::Battery(7),
                Step::Battery(100)
            ]
        );
    }

    #[test]
    fn side_tokens_name_the_wheel() {
        use Side::{Left, Right};
        let g = Step::Gesture;
        assert_eq!(
            parse_steps("L:LONG L:TURN-1 L:RELEASE-1 R:CLICK CLICK L:DCLICK").unwrap(),
            [
                g(Gesture::LongPress, Left),
                g(Gesture::Turn(-1), Left),
                g(Gesture::PressEnd, Left),
                g(Gesture::LongPressRelease { turned: -1 }, Left),
                g(Gesture::Click, Right),
                g(Gesture::Click, Right),
                g(Gesture::DoubleClick, Left),
            ]
        );
        assert_eq!(
            parse_steps("L:CW2 R:CCW L:PRESS").unwrap(),
            [
                g(Gesture::Turn(-1), Left),
                g(Gesture::Turn(-1), Left),
                g(Gesture::Turn(1), Right),
                g(Gesture::Click, Left),
            ]
        );
        // A bare legacy token is unchanged.
        assert_eq!(
            parse_steps("CW").unwrap(),
            [Step::Input(Input::Encoder(EncoderEvent::Cw))]
        );
        for bad in [
            "L:",
            "L:1",
            "R:WAIT5",
            "L:PLUG",
            "L:R:CLICK",
            "L:TURN+0",
            "X:CLICK",
        ] {
            assert!(parse_steps(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn power_tokens_reject_bad_levels() {
        for bad in [
            "BATTERY",
            "BATTERY101",
            "BATTERY-5",
            "BATTERY+5",
            "BATTERYx",
        ] {
            assert!(parse_steps(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn power_after_rules() {
        let cur = Step::power_baseline();
        assert_eq!(
            Step::Plug.power_after(cur),
            Some(PowerState {
                level_pct: 50,
                plugged: true,
                charging: true
            })
        );
        let plugged = Step::Plug.power_after(cur).unwrap();
        assert_eq!(Step::Unplug.power_after(plugged), Some(cur));
        assert_eq!(Step::Battery(9).power_after(cur).unwrap().level_pct, 9);
        let full = Step::Full.power_after(cur).unwrap();
        assert!(full.is_full());
        assert_eq!(Step::Boot.power_after(cur), None);
        assert!(Step::Plug.is_power() && !Step::Boot.is_power() && !Step::Wait(1).is_power());
    }
}
