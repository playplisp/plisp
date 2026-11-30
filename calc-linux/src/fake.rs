//! Doubles for the rig's USB side (CADR-0033): a unit that flashes, reports its chip, answers on
//! its serial port and takes an OTP write, as `hosted::Ports` and `hosted::Runner`.
use crate::hosted::{Pending, Port, Ports, Runner};
use calc_core::services::HostError;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

/// The unit under test. Shared by the port and the runner, as on a real rig.
#[derive(Debug, Clone)]
pub struct FakeUnit {
    pub chip: Option<String>,
    pub fail_flash: bool,
    /// What a line sent to its serial port gets back (`None`: silence).
    pub answer: fn(&str) -> Option<String>,
    /// Every command run, in order.
    pub ran: Vec<Vec<String>>,
    pub fused: Vec<String>,
    /// A flash that runs until it is killed (STOP mid-flash).
    pub hold_flash: bool,
    /// Commands killed by STOP.
    pub killed: usize,
}

impl Default for FakeUnit {
    fn default() -> Self {
        FakeUnit {
            chip: Some("0xe48bff57bb2b6a2f".into()),
            fail_flash: false,
            answer: |l| (l == "(+ 1 1)").then(|| "2".to_string()),
            ran: Vec::new(),
            fused: Vec::new(),
            hold_flash: false,
            killed: 0,
        }
    }
}

#[derive(Clone, Default)]
pub struct Unit(pub Rc<RefCell<FakeUnit>>);

impl Unit {
    /// What `argv` does to the unit: picotool's load, info and otp, and anything else succeeds.
    fn run(&self, argv: &[String]) -> (bool, String) {
        let mut u = self.0.borrow_mut();
        u.ran.push(argv.to_vec());
        let chip = u.chip.clone();
        let info = chip
            .as_ref()
            .map(|c| format!("Device Information\n chipid: {c}\n"));
        match (
            argv.first().map(String::as_str),
            argv.get(1).map(String::as_str),
        ) {
            (Some("picotool"), Some("load")) if u.fail_flash => (
                false,
                "No accessible RP-series devices in BOOTSEL mode".into(),
            ),
            (Some("picotool"), Some("load" | "info")) => {
                info.map_or((false, "no device".into()), |i| (true, i))
            }
            (Some("picotool"), Some("otp")) => {
                if let Some(c) = chip {
                    u.fused.push(c);
                }
                (true, "OTP rows written".into())
            }
            _ => (true, String::new()),
        }
    }
}

struct Done(Option<(bool, String)>);

impl Pending for Done {
    fn poll(&mut self) -> Option<(bool, String)> {
        self.0.take()
    }
}

/// A flash held on (`hold_flash`): it never ends by itself.
struct Held(Unit);

impl Pending for Held {
    fn poll(&mut self) -> Option<(bool, String)> {
        None
    }
    fn kill(&mut self) {
        self.0.0.borrow_mut().killed += 1;
    }
}

impl Runner for Unit {
    fn start(&mut self, argv: Vec<String>) -> Box<dyn Pending> {
        if self.0.borrow().hold_flash && argv.get(1).map(String::as_str) == Some("load") {
            self.0.borrow_mut().ran.push(argv);
            return Box::new(Held(self.clone()));
        }
        Box::new(Done(Some(self.run(&argv))))
    }
    fn run_now(&mut self, argv: Vec<String>) -> (bool, String) {
        self.run(&argv)
    }
}

struct UnitPort {
    unit: Unit,
    waiting: VecDeque<String>,
}

impl Port for UnitPort {
    fn send(&mut self, line: &str) -> Result<(), HostError> {
        if let Some(a) = (self.unit.0.borrow().answer)(line) {
            self.waiting.push_back(a);
        }
        Ok(())
    }
    fn poll(&mut self) -> Option<Result<String, HostError>> {
        self.waiting.pop_front().map(Ok)
    }
}

impl Ports for Unit {
    fn open(&mut self, port: &str) -> Result<Box<dyn Port>, HostError> {
        if port != "unit" {
            return Err(HostError::NoSuch);
        }
        Ok(Box::new(UnitPort {
            unit: self.clone(),
            waiting: VecDeque::new(),
        }))
    }
}
