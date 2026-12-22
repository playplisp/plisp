//! The rig's GPIO lines, and who may touch each (`docs/integration-contracts/lx-pl-contract.md` §2).
//!
//! - **Lamps and the buzzer** are the app's: it drives them with `:io/pin` and `:io/write`.
//! - **Buttons** become keys for the app (START is `:k/eq`), never `:io/read`: one way in.
//! - **Cradle, pogo and the two OTP hold buttons** are the rig peer's only. The app asks the peer
//!   for a contact check or an OTP write; it cannot read or fake those lines itself.
//!
//! The numbers are stubs (BCM numbers on the CM5's `gpiochip0`) until WS-FK's pin map lands
//! (WS-FK-1); `RigPins::from_edn` reads that file when it exists.
use crate::edn::{self, Edn};
use calc_core::Key;
use calc_core::services::{IoError, PinMode};
use std::collections::BTreeMap;

/// One GPIO line, by its offset on the chip.
pub type Line = u32;

const NO_POGO: &str = "no pogo sense lines: the contact check would check nothing";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RigPins {
    pub chip: String,
    /// Lamp name (`green`, `amber`, `red`, `buzzer`) to line. The app's pins.
    pub lamps: BTreeMap<String, Line>,
    /// Button line to the key it is for the app.
    pub buttons: Vec<(Line, Key)>,
    /// High while a unit sits fully in the cradle (a microswitch at the end stop).
    pub seated: Line,
    /// High while the pogo arm is down and latched.
    pub arm: Line,
    /// Sense lines that read high only when their pogo pin touches its pad (a loop-back pad pair).
    pub pogo: Vec<Line>,
    /// The two buttons, one each side of the screen, held together to allow an OTP write.
    pub otp_hold: [Line; 2],
    /// STOP, the rig's second button (`docs/design/factory-test.md` §25.7). The peer acts on it
    /// first (unit power off, the arm let go, every running tool killed), then the app gets `:k/c`.
    pub stop: Line,
    /// Out, the peer's only: high powers the unit. High only while seated, the arm closed and no
    /// STOP since the unit went in.
    pub power: Line,
    /// Out, the peer's only: high lets go of the arm (or the lid), from STOP until the unit is out.
    pub release: Line,
}

impl Default for RigPins {
    fn default() -> Self {
        RigPins {
            chip: "/dev/gpiochip0".into(),
            lamps: [("green", 17), ("amber", 27), ("red", 22), ("buzzer", 12)]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
            buttons: vec![(5, Key::Eq), (6, Key::Del), (13, Key::Ans), (19, Key::Mr)],
            seated: 26,
            arm: 16,
            pogo: vec![20, 21],
            otp_hold: [23, 24],
            stop: 25,
            power: 4,
            release: 18,
        }
    }
}

/// The key names a pin map may give a button.
fn key_of(name: &str) -> Option<Key> {
    Some(match name {
        "start" => Key::Eq,
        "retry" => Key::Del,
        "call" => Key::Ans,
        "lang" => Key::Mr,
        _ => return None,
    })
}

impl RigPins {
    /// `{:chip "/dev/gpiochip0" :lamps {:green 17 ...} :buttons {:start 5 ...} :seated 26 :arm 16
    /// :pogo [20 21] :otp-hold [23 24] :stop 25 :power 4 :release 18}`. A missing key keeps its default.
    pub fn from_edn(text: &str) -> Result<RigPins, String> {
        let v = edn::read(text)?;
        let mut p = RigPins::default();
        let line = |e: &Edn| {
            e.as_int()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("a line is not a number")
        };
        if let Some(c) = v.get("chip").and_then(Edn::as_str) {
            p.chip = c.to_string();
        }
        if let Some(Edn::Map(m)) = v.get("lamps") {
            p.lamps.clear();
            for (k, n) in m {
                p.lamps.insert(
                    k.as_kw().ok_or("a lamp name is not a keyword")?.to_string(),
                    line(n)?,
                );
            }
        }
        if let Some(Edn::Map(m)) = v.get("buttons") {
            p.buttons.clear();
            for (k, n) in m {
                let name = k.as_kw().ok_or("a button name is not a keyword")?;
                p.buttons.push((
                    line(n)?,
                    key_of(name).ok_or(format!("no key for button {name}"))?,
                ));
            }
        }
        if let Some(n) = v.get("seated") {
            p.seated = line(n)?;
        }
        if let Some(n) = v.get("arm") {
            p.arm = line(n)?;
        }
        if let Some(Edn::Vec(ns)) = v.get("pogo") {
            p.pogo = ns.iter().map(line).collect::<Result<_, _>>()?;
        }
        if let Some(Edn::Vec(ns)) = v.get("otp-hold") {
            let ns: Vec<Line> = ns.iter().map(line).collect::<Result<_, _>>()?;
            p.otp_hold = ns.try_into().map_err(|_| "otp-hold needs two lines")?;
        }
        if let Some(n) = v.get("stop") {
            p.stop = line(n)?;
        }
        if let Some(n) = v.get("power") {
            p.power = line(n)?;
        }
        if let Some(n) = v.get("release") {
            p.release = line(n)?;
        }
        // The bench rig has no pogo bed: `:bench true` allows an empty `:pogo []`. Every other
        // station still needs sense lines, or its contact check would check nothing.
        let bench = matches!(v.get("bench"), Some(Edn::Bool(true)));
        p.check_lines()?;
        if p.pogo.is_empty() && !bench {
            return Err(NO_POGO.into());
        }
        Ok(p)
    }

    /// No line has two jobs.
    pub fn check(&self) -> Result<(), String> {
        if self.pogo.is_empty() {
            return Err(NO_POGO.into());
        }
        self.check_lines()
    }

    fn check_lines(&self) -> Result<(), String> {
        let mut seen = std::collections::BTreeSet::new();
        let all = self
            .lamps
            .values()
            .copied()
            .chain(self.buttons.iter().map(|b| b.0))
            .chain([self.seated, self.arm])
            .chain(self.pogo.iter().copied())
            .chain(self.otp_hold)
            .chain([self.stop, self.power, self.release]);
        for l in all {
            if !seen.insert(l) {
                return Err(format!("line {l} has two jobs"));
            }
        }
        Ok(())
    }

    /// True if the app may drive `line` (a lamp or the buzzer).
    pub fn app_may_drive(&self, line: Line) -> bool {
        self.lamps.values().any(|l| *l == line)
    }

    /// The cradle and pogo lines: the app may read them (its contact check).
    pub fn app_may_read(&self, line: Line) -> bool {
        line == self.seated || line == self.arm || self.pogo.contains(&line)
    }

    /// Every input line the host reads.
    pub fn inputs(&self) -> Vec<Line> {
        let mut v: Vec<Line> = self.buttons.iter().map(|b| b.0).collect();
        v.extend([self.seated, self.arm]);
        v.extend(&self.pogo);
        v.extend(self.otp_hold);
        v.push(self.stop);
        v
    }
}

/// GPIO lines, the way the rig uses them. `CdevLines` is the CM5's (libgpiod's character device
/// through `gpiocdev`, feature `hw`); `FakeLines` is the harness's.
pub trait Lines {
    fn setup(&mut self, line: Line, mode: PinMode) -> Result<(), IoError>;
    fn write(&mut self, line: Line, high: bool) -> Result<(), IoError>;
    fn read(&mut self, line: Line) -> Result<bool, IoError>;
}

/// Lines in memory: a test sets inputs and reads back outputs.
#[derive(Debug, Default, Clone)]
pub struct FakeLines {
    pub modes: BTreeMap<Line, PinMode>,
    pub levels: BTreeMap<Line, bool>,
    /// Every write, in order.
    pub writes: Vec<(Line, bool)>,
}

impl FakeLines {
    pub fn set(&mut self, line: Line, high: bool) {
        self.levels.insert(line, high);
    }
    pub fn level(&self, line: Line) -> bool {
        self.levels.get(&line).copied().unwrap_or(false)
    }
}

impl Lines for FakeLines {
    fn setup(&mut self, line: Line, mode: PinMode) -> Result<(), IoError> {
        self.modes.insert(line, mode);
        if mode == PinMode::Out {
            self.levels.insert(line, false);
        }
        Ok(())
    }
    fn write(&mut self, line: Line, high: bool) -> Result<(), IoError> {
        if self.modes.get(&line) != Some(&PinMode::Out) {
            return Err(IoError::BadPin);
        }
        self.levels.insert(line, high);
        self.writes.push((line, high));
        Ok(())
    }
    fn read(&mut self, line: Line) -> Result<bool, IoError> {
        Ok(self.level(line))
    }
}

/// The CM5's lines through the kernel's GPIO character device (`gpiocdev`, pure Rust over the
/// uAPI v2 that libgpiod uses). One request per line, so the app's lamps and the peer's inputs
/// never share one.
#[cfg(all(feature = "hw", target_os = "linux"))]
pub struct CdevLines {
    chip: String,
    reqs: BTreeMap<Line, gpiocdev::Request>,
}

#[cfg(all(feature = "hw", target_os = "linux"))]
impl CdevLines {
    pub fn new(chip: &str) -> CdevLines {
        CdevLines {
            chip: chip.to_string(),
            reqs: BTreeMap::new(),
        }
    }
}

#[cfg(all(feature = "hw", target_os = "linux"))]
impl Lines for CdevLines {
    fn setup(&mut self, line: Line, mode: PinMode) -> Result<(), IoError> {
        use gpiocdev::line::{Bias, Value};
        self.reqs.remove(&line);
        let mut b = gpiocdev::Request::builder();
        b.on_chip(&self.chip)
            .with_consumer("plisp-rig")
            .with_line(line);
        match mode {
            PinMode::Out => {
                b.as_output(Value::Inactive);
            }
            PinMode::In => {
                b.as_input().with_bias(Bias::Disabled);
            }
            PinMode::Up => {
                b.as_input().with_bias(Bias::PullUp);
            }
            PinMode::Down => {
                b.as_input().with_bias(Bias::PullDown);
            }
            PinMode::Adc => return Err(IoError::BadArg),
        }
        let r = b.request().map_err(|_| IoError::Busy)?;
        self.reqs.insert(line, r);
        Ok(())
    }
    fn write(&mut self, line: Line, high: bool) -> Result<(), IoError> {
        use gpiocdev::line::Value;
        let r = self.reqs.get(&line).ok_or(IoError::BadPin)?;
        r.set_value(line, if high { Value::Active } else { Value::Inactive })
            .map_err(|_| IoError::BadPin)
    }
    fn read(&mut self, line: Line) -> Result<bool, IoError> {
        use gpiocdev::line::Value;
        let r = self.reqs.get(&line).ok_or(IoError::BadPin)?;
        Ok(r.value(line).map_err(|_| IoError::BadPin)? == Value::Active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_map_reads_and_a_line_with_two_jobs_is_refused() {
        let p = RigPins::from_edn(
            "{:lamps {:green 2 :red 3} :buttons {:start 9} :pogo [7 8] :stop 10}",
        )
        .unwrap();
        assert_eq!(p.lamps["green"], 2);
        assert_eq!(p.buttons, vec![(9, Key::Eq)]);
        assert_eq!((p.stop, p.power, p.release), (10, 4, 18));
        assert!(RigPins::from_edn("{:buttons {:start 4}}").is_err()); // 4 is the unit's power
        assert!(p.app_may_drive(3) && !p.app_may_drive(7));
        assert!(RigPins::from_edn("{:lamps {:green 26}}").is_err()); // 26 is `seated`
        assert!(RigPins::from_edn("{:buttons {:jump 4}}").is_err());
        // An empty :pogo is the bench's, and only when it says so.
        assert!(RigPins::from_edn("{:pogo []}").is_err());
        let b = RigPins::from_edn("{:bench true :pogo []}").unwrap();
        assert!(b.pogo.is_empty());
        assert!(RigPins::from_edn("{:bench true :pogo [5]}").is_err()); // 5 is a button
        RigPins::default().check().unwrap();
    }
}
