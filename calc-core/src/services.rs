//! `Services` — the core's only door to the outside world. Contract: docs/CONTRACTS.md §13.
//!
//! calc-core never calls hardware, firmware or simulator code. Everything the runtime needs from
//! outside — saved state (`ans`, `m`, history), time, and the "C pressed during a long
//! evaluation" signal — comes through this one trait. calc-fw-rp2350, calc-sim, calc-host and
//! calc-qemu each implement it. Treat it as a public API: add methods only with a default body and
//! a bumped `SERVICES_VERSION`, and document every change in §13.
//!
//! Display is deliberately not here: the core never draws. It exposes `editor::View`, and the
//! device (calc-device's renderer) pulls it. Input likewise arrives as `Editor::input` calls.
use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// The version of this trait. 1 = load/save/now/cancel/busy; 2 adds `device_info`, `pref_get`,
/// `pref_set` (§13, §15.6); 3 adds `power` and `PowerState` (§16); 4 adds the app store, `store_get`
/// and `store_commit` (§20.1, CADR-0118); 5 adds `io`, `IoOp` and `IoError` (§20.7, CADR-0137); 6 adds
/// `host` and `host_poll`, the capabilities of a hosted target (§20.12, CADR-0215).
pub const SERVICES_VERSION: u32 = 7;

/// (v5) The most bytes one `IoOp` sends or reads back (CADR-0137).
pub const IO_MAX_TRANSFER: usize = 256;
/// (v5) The longest one `IoOp` may take on a bus, in ms, before it is `Timeout`.
pub const IO_TIMEOUT_MS: u64 = 20;

/// (v5) How a pin is set up by `IoOp::Pin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinMode {
    /// An input with no pull.
    In,
    /// An input with a pull-up.
    Up,
    /// An input with a pull-down.
    Down,
    /// A push-pull output, low until written.
    Out,
    /// An analog input; `Read` gives its value, 0..=4095.
    Adc,
}

/// (v5) One pin or bus operation of an app with `:uses #{:io}` (CADR-0137). The target checks the
/// pin and the arguments against its board; the core does not know the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoOp<'a> {
    Pin {
        pin: u8,
        mode: PinMode,
    },
    Write {
        pin: u8,
        high: bool,
    },
    /// `permille` 0..=1000 of the period high.
    Pwm {
        pin: u8,
        hz: u32,
        permille: u16,
    },
    /// A digital level (0 or 1), or an ADC value for an `Adc` pin, in `out[0..2]` little-endian.
    Read {
        pin: u8,
    },
    /// Write `out` to the 7-bit `addr`, then read as many bytes as `io`'s buffer holds (an empty
    /// buffer: a write only).
    I2c {
        addr: u8,
        out: &'a [u8],
    },
    /// Full duplex: reads `out.len()` bytes back into the buffer.
    Spi {
        out: &'a [u8],
        hz: u32,
        mode: u8,
    },
    Uart {
        out: &'a [u8],
    },
    /// Every pin the apps may use goes back to an input with no pull, every bus stops. At boot, when
    /// an app ends, fails or leaves the front, and before sleep.
    Reset,
}

/// (v5) Why an `IoOp` failed. A closed list: a new reason is a new `SERVICES_VERSION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoError {
    /// This target has no pins for apps.
    Unsupported,
    /// The pin is not one apps may use, or not set up for this operation.
    BadPin,
    /// An argument is out of range (a size over `IO_MAX_TRANSFER`, a rate, a mode).
    BadArg,
    /// The bus or pin is in use.
    Busy,
    /// No device answered on I2C.
    NoAck,
    /// The operation took over `IO_TIMEOUT_MS`.
    Timeout,
    /// Data came faster than it was read.
    Overrun,
}

impl IoError {
    /// The keyword of `[:io/error tag reason]`, without its colon.
    pub const fn reason(self) -> &'static str {
        match self {
            IoError::Unsupported => "unsupported",
            IoError::BadPin => "bad-pin",
            IoError::BadArg => "bad-arg",
            IoError::Busy => "busy",
            IoError::NoAck => "no-ack",
            IoError::Timeout => "timeout",
            IoError::Overrun => "overrun",
        }
    }
}

/// (v6) One call to a hosted target's capabilities (CADR-0215, CONTRACTS §20.12). `app` is the
/// calling app's id: the host keeps each app's ports, tools, files and events apart. Every name is
/// logical, from the host's own tables: a serial port (`"unit"`), a tool (`"flash"`), a file in the
/// app's own folder (one plain part, checked by the app host). The app never gives a path or a
/// command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOp<'a> {
    /// Open the port; its lines come back from `host_poll`.
    SerialOpen { app: &'a str, port: &'a str },
    /// Send one line; the host adds the line end.
    SerialSend { app: &'a str, port: &'a str, line: &'a str },
    SerialClose { app: &'a str, port: &'a str },
    /// Append `line` and a line end to the file `name` in `app`'s folder.
    FileAppend { app: &'a str, name: &'a str, line: &'a str },
    /// The whole file: `HostDone::Data`.
    FileRead { app: &'a str, name: &'a str },
    /// Copy the file to the export folder (the USB stick, the gadget drive).
    FileExport { app: &'a str, name: &'a str },
    /// Start the named tool with its arguments (names and values, the host checks them against its
    /// table): `HostDone::Started(job)`, then `HostEvent::ToolDone` from `host_poll`.
    ToolRun { app: &'a str, tool: &'a str, args: &'a [(&'a str, &'a str)] },
    /// Ed25519 with the host's key over `app`, one zero byte, then `bytes` (so one app cannot sign
    /// as another): `HostDone::Data` of 64 bytes.
    Sign { app: &'a str, bytes: &'a [u8] },
    /// SHA-256: `HostDone::Data` of 32 bytes.
    Sha256 { bytes: &'a [u8] },
    /// Close every port of `app` and forget its running tools and waiting events. The app host
    /// sends it when the app loads and after it fails.
    Release { app: &'a str },
}

/// (v6) What a `host` call did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostDone {
    Done,
    Data(Vec<u8>),
    /// A tool is running; its result comes as `HostEvent::ToolDone` with this job number.
    Started(u32),
}

/// (v6) What a hosted target says later, from `host_poll`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostEvent {
    SerialLine { port: String, line: String },
    SerialError { port: String, error: HostError },
    /// `code` is a station error code (`"F3-01"`) when the tool's table gives one.
    ToolDone { job: u32, ok: bool, out: String, code: Option<String> },
}

/// (v6) Why a `host` call failed. A closed list: a new reason is a new `SERVICES_VERSION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostError {
    /// This target has no such capability (every target but a hosted one).
    Unsupported,
    /// No port, tool or file of that name.
    NoSuch,
    /// An argument the host's table does not allow.
    BadArg,
    /// The port or tool is in use.
    Busy,
    /// The host refused: a guard did not hold (the OTP write, CADR-0215 decision 3).
    Refused,
    /// The operation failed (I/O, the device went away).
    Failed,
}

impl HostError {
    /// The keyword of an error event, without its colon.
    pub const fn reason(self) -> &'static str {
        match self {
            HostError::Unsupported => "unsupported",
            HostError::NoSuch => "no-such",
            HostError::BadArg => "bad-arg",
            HostError::Busy => "busy",
            HostError::Refused => "refused",
            HostError::Failed => "failed",
        }
    }
}

/// (v6) The longest line, file content, signed text or tool output one call carries, in bytes.
pub const HOST_MAX_BYTES: usize = 16 * 1024;

/// (v4) The most one app may declare in its `:store` map: the sum of its keys' caps.
pub const STORE_APP_MAX: usize = 256 * 1024;
/// (v4) The most one key may declare. One value is in the heap while it is saved or read.
pub const STORE_VALUE_MAX: usize = 32 * 1024;
/// (v4) The longest key, as `:snake/save` without the colon, in bytes.
pub const STORE_KEY_MAX: usize = 64;

/// (v4) Why a save was refused (CADR-0054 decision 3). The old state is kept in every case. A closed
/// list: a new reason is a new `SERVICES_VERSION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveError {
    /// This target has no store.
    Unsupported,
    /// The key is too long, or a value is over `STORE_VALUE_MAX`.
    TooBig,
    /// The store is full.
    NoSpace,
    /// The heap could not hold the value while it was made ready.
    NoMemory,
    /// The battery is too low for a safe write.
    LowPower,
    /// The storage failed.
    Failed,
}

impl SaveError {
    /// The keyword of `[:store/refused keys reason]`, without its colon.
    pub const fn reason(self) -> &'static str {
        match self {
            SaveError::Unsupported => "unsupported",
            SaveError::TooBig => "too-big",
            SaveError::NoSpace => "no-space",
            SaveError::NoMemory => "no-memory",
            SaveError::LowPower => "low-power",
            SaveError::Failed => "failed",
        }
    }
}

/// (v4) One write of a save: the key, and its new value, or `None` to delete it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreWrite {
    pub key: String,
    pub value: Option<Vec<u8>>,
}

/// (v3) Power facts from the target (§16). Only meaningful when `Services::power` returns `Some`.
///
/// `level_pct` is `0..=100` (values above 100 are clamped by readers). The three flags are
/// independent facts as the hardware reports them:
/// - `plugged`: USB power (VBUS) is present.
/// - `charging`: the charger is actively charging (implies `plugged`; a target must not report
///   `charging && !plugged`, and readers treat it as `plugged`).
///
/// "Full" is derived, never stored: `plugged && !charging && level_pct == 100` (`is_full`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PowerState {
    pub level_pct: u8,
    pub plugged: bool,
    pub charging: bool,
}

impl PowerState {
    /// Plugged, charge finished, battery at 100 %.
    pub const fn is_full(&self) -> bool {
        self.plugged && !self.charging && self.level_pct >= 100
    }
}

/// What the About app shows (§15.6). Every field is best effort: `None` = "not available here".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// "Pocket", "Scientific", or the `-E` exam model.
    pub model: String,
    /// Serial number from OTP, if the target has one.
    pub serial: Option<String>,
    pub firmware_version: String,
    /// Short build hash.
    pub build_hash: String,
    /// Clojure runtime version.
    pub runtime_version: String,
    pub flash_used: Option<u32>,
    pub flash_free: Option<u32>,
    pub installed_apps: u32,
    /// Battery or cell status as text, if the hardware can report it.
    pub power: Option<String>,
}

/// The model name About and the boot animation show. The unbranded build (PLI-75) says only what
/// the thing is.
pub const MODEL_NAME: &str = if cfg!(feature = "unbranded") {
    "Calculator"
} else {
    "Pocket"
};

impl Default for DeviceInfo {
    fn default() -> Self {
        DeviceInfo {
            model: MODEL_NAME.to_string(),
            serial: None,
            firmware_version: env!("CARGO_PKG_VERSION").to_string(),
            build_hash: "unknown".to_string(),
            runtime_version: env!("CARGO_PKG_VERSION").to_string(),
            flash_used: None,
            flash_free: None,
            installed_apps: 0,
            power: None,
        }
    }
}

pub trait Services {
    /// The last saved state snapshot, or `None` if there is none (first boot) or it cannot be
    /// read. The bytes are opaque to the implementation (see `editor::Snapshot`, §13).
    fn load_state(&mut self) -> Option<Vec<u8>>;

    /// Save a state snapshot. Must be power-loss safe: after a crash at any moment, the next
    /// `load_state` returns either the previous snapshot or this one, never a mix (R§9).
    fn save_state(&mut self, bytes: &[u8]);

    /// Monotonic milliseconds since an arbitrary start (auto-off, the input cue).
    fn now_ms(&mut self) -> u64;

    /// Polled by long evaluations. `true` aborts the evaluation with the error "cancelled"
    /// (R§12, rev 6: "C cancels"; SHIFT then C too, since the implementation reads the physical
    /// key). Default: never.
    fn cancel_requested(&mut self) -> bool {
        false
    }

    /// Called once when an evaluation has run long enough to deserve a busy indicator (R§12).
    /// Default: nothing.
    fn busy(&mut self) {}

    /// (v2) Facts about this device for About. Default: `DeviceInfo::default()`.
    fn device_info(&mut self) -> DeviceInfo {
        DeviceInfo::default()
    }

    /// (v2) A saved system preference (`u32`-valued), or `None` if never set. Default: `None`.
    fn pref_get(&mut self, key: &str) -> Option<u32> {
        let _ = key;
        None
    }

    /// (v2) Save a preference; must survive a power cycle where the target has storage.
    /// Default: no-op.
    fn pref_set(&mut self, key: &str, value: u32) {
        let _ = (key, value);
    }

    /// (v3) Battery and USB state, polled by the shell each tick (§16). `None` = this target has
    /// no power information (no battery glyph, no power animations). Must be cheap and must not
    /// block. Default: `None`.
    fn power(&mut self) -> Option<PowerState> {
        None
    }

    /// (v4) The saved value of `key` of `app`, or `None` if there is none or it cannot be read.
    /// `app` is `AppId::as_str`, at most 64 bytes, compared byte for byte; a key has no colon.
    /// Default: `None`.
    fn store_get(&mut self, app: &str, key: &str) -> Option<Vec<u8>> {
        let _ = (app, key);
        None
    }

    /// (v4) Save all `writes` of `app`, or none: after a crash at any moment every key has its old
    /// value or every key its new one. `writes` gives one value at a time, so the heap holds one; the
    /// target puts each in storage, not in use yet, and makes them current together at the end. An
    /// `Err` from `writes` ends the save with that reason. A key given twice: the last one wins. No
    /// writes: `Ok`. `Err`: nothing changed. `writes` must not call any `Services` method, or evaluate. The caller (the app host) holds the app to its declared
    /// caps. Default: `Unsupported`.
    fn store_commit(
        &mut self,
        app: &str,
        writes: &mut dyn Iterator<Item = Result<StoreWrite, SaveError>>,
    ) -> Result<(), SaveError> {
        let _ = (app, writes);
        Err(SaveError::Unsupported)
    }

    /// (v5) Do one pin or bus operation now (CADR-0137). `out` is the buffer for what comes back;
    /// `Ok(n)` is the number of bytes put in it (0 for an operation that reads nothing). Must return
    /// within `IO_TIMEOUT_MS`. The shell calls `IoOp::Reset` on every target and ignores its
    /// result. Default: `Unsupported`.
    fn io(&mut self, op: IoOp<'_>, out: &mut [u8]) -> Result<usize, IoError> {
        let _ = (op, out);
        Err(IoError::Unsupported)
    }

    /// (v6) Do one call to a hosted target's capabilities (CADR-0215). Must not block for long: a
    /// tool runs in the background and answers through `host_poll`. Default: `Unsupported`.
    fn host(&mut self, op: HostOp<'_>) -> Result<HostDone, HostError> {
        let _ = op;
        Err(HostError::Unsupported)
    }

    /// (v6) The next thing a hosted target has to say to `app` (a line on a port it opened, the end
    /// of a tool it ran), or `None`. Another app's events stay with the host. Polled each tick while
    /// the app is in front. Default: `None`.
    fn host_poll(&mut self, app: &str) -> Option<HostEvent> {
        let _ = app;
        None
    }

    /// (v7) Today's date on the host's wall clock, in the host's own UTC offset (a station: its
    /// factory's), or `None` when the host does not know the time. Apps see it as `:today` in `cx`
    /// (WS-PL-28). Default: `None`.
    fn today(&mut self) -> Option<Date> {
        None
    }
}

/// (v7) A calendar date, as `Services::today` gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

impl Date {
    /// `"YYYY-MM-DD"`, or `None` when this is not a date (month 1–12, day 1 to the month's last,
    /// year 1–9999).
    pub fn iso(self) -> Option<alloc::string::String> {
        let Date { year, month, day } = self;
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let last = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return None,
        };
        ((1..=9999).contains(&year) && (1..=last).contains(&day))
            .then(|| alloc::format!("{year:04}-{month:02}-{day:02}"))
    }
}

/// The `io` calls `MemoryServices` keeps.
const IO_LOG_MAX: usize = 1024;

/// (v5) One `io` call as `MemoryServices` keeps it, with the bytes it sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IoCall {
    Pin { pin: u8, mode: PinMode },
    Write { pin: u8, high: bool },
    Pwm { pin: u8, hz: u32, permille: u16 },
    Read { pin: u8 },
    I2c { addr: u8, out: Vec<u8>, read: usize },
    Spi { out: Vec<u8>, hz: u32, mode: u8 },
    Uart { out: Vec<u8> },
    Reset,
}

impl IoCall {
    fn of(op: &IoOp<'_>, read: usize) -> IoCall {
        match *op {
            IoOp::Pin { pin, mode } => IoCall::Pin { pin, mode },
            IoOp::Write { pin, high } => IoCall::Write { pin, high },
            IoOp::Pwm { pin, hz, permille } => IoCall::Pwm { pin, hz, permille },
            IoOp::Read { pin } => IoCall::Read { pin },
            IoOp::I2c { addr, out } => IoCall::I2c {
                addr,
                out: out.to_vec(),
                read,
            },
            IoOp::Spi { out, hz, mode } => IoCall::Spi {
                out: out.to_vec(),
                hz,
                mode,
            },
            IoOp::Uart { out } => IoCall::Uart { out: out.to_vec() },
            IoOp::Reset => IoCall::Reset,
        }
    }
}

/// A `Services` that keeps the snapshot in memory and counts time by hand. Used by tests and by
/// hosts that do not persist (calc-host without `--state`). `tick` advances the clock.
#[derive(Debug, Default, Clone)]
pub struct MemoryServices {
    pub saved: Option<Vec<u8>>,
    pub now: u64,
    pub saves: usize,
    /// In-memory preferences (v2).
    pub prefs: BTreeMap<String, u32>,
    /// What `power()` reports (v3). `None` (the default) = no power information.
    pub power: Option<PowerState>,
    /// The app store (v4), by app and key.
    pub store: BTreeMap<(String, String), Vec<u8>>,
    /// `Some`: every save is refused with this reason (for tests).
    pub refuse: Option<SaveError>,
    /// The bytes of values the store holds at most (a device counts blocks); `None` is no limit.
    pub store_limit: Option<usize>,
    /// (v5) Every `io` call, in order.
    pub io_log: Vec<IoCall>,
    /// (v5) The scripted answers to `io` calls other than `Reset`, first first. Each is the bytes
    /// that come back (cut to the buffer) or an error. Empty: `Unsupported`.
    pub io_replies: alloc::collections::VecDeque<Result<Vec<u8>, IoError>>,
    /// (v6) Every `host` call, in order, as text (`HostOp`'s `Debug`), the last 1024.
    pub host_log: Vec<String>,
    /// (v6) The scripted answers to `host` calls, first first. Empty: `Unsupported`.
    pub host_replies: alloc::collections::VecDeque<Result<HostDone, HostError>>,
    /// (v6) What `host_poll` gives, by app, first first.
    pub host_events: alloc::collections::VecDeque<(String, HostEvent)>,
    /// (v7) What `today` gives. `None` (the default): the host does not know the time.
    pub today: Option<Date>,
}

impl MemoryServices {
    pub fn tick(&mut self, ms: u64) {
        self.now += ms;
    }
}

impl Services for MemoryServices {
    fn load_state(&mut self) -> Option<Vec<u8>> {
        self.saved.clone()
    }
    fn save_state(&mut self, bytes: &[u8]) {
        // The store is storage (flash on the device), not calc-core's heap: on std hosts it does
        // not count against the budget (CONTRACTS §18.3). The old copy is dropped first, so two
        // copies never live at once.
        self.saved = None;
        self.saved = Some(crate::mem::uncounted(|| bytes.to_vec()));
        self.saves += 1;
    }
    fn now_ms(&mut self) -> u64 {
        self.now
    }
    fn pref_get(&mut self, key: &str) -> Option<u32> {
        self.prefs.get(key).copied()
    }
    fn pref_set(&mut self, key: &str, value: u32) {
        self.prefs.insert(key.to_string(), value);
    }
    fn power(&mut self) -> Option<PowerState> {
        self.power
    }
    fn store_get(&mut self, app: &str, key: &str) -> Option<Vec<u8>> {
        // The copy is the caller's, in the heap that is counted.
        let (app, key) = crate::mem::uncounted(|| (app.to_string(), key.to_string()));
        self.store.get(&(app, key)).cloned()
    }
    fn store_commit(
        &mut self,
        app: &str,
        writes: &mut dyn Iterator<Item = Result<StoreWrite, SaveError>>,
    ) -> Result<(), SaveError> {
        if let Some(why) = self.refuse {
            return Err(why);
        }
        // Storage, so not counted (as `save_state`).
        let mut next = crate::mem::uncounted(|| self.store.clone());
        for w in writes {
            let w = w?;
            let len = w.value.as_ref().map_or(0, |v| v.len());
            if w.key.len() > STORE_KEY_MAX || len > STORE_VALUE_MAX {
                return Err(SaveError::TooBig);
            }
            crate::mem::uncounted(|| {
                let key = (app.to_string(), w.key.as_str().to_string());
                match &w.value {
                    Some(v) => next.insert(key, v.as_slice().to_vec()),
                    None => next.remove(&key),
                };
            });
        }
        let total: usize = next.values().map(|v| v.len()).sum();
        if self.store_limit.is_some_and(|max| total > max) {
            return Err(SaveError::NoSpace);
        }
        self.store = next;
        Ok(())
    }
    fn io(&mut self, op: IoOp<'_>, out: &mut [u8]) -> Result<usize, IoError> {
        let call = crate::mem::uncounted(|| IoCall::of(&op, out.len()));
        // A long run (calc-sim) keeps the last calls only.
        if self.io_log.len() >= IO_LOG_MAX {
            self.io_log.remove(0);
        }
        crate::mem::uncounted(|| self.io_log.push(call));
        if op == IoOp::Reset {
            return Ok(0);
        }
        let bytes = self
            .io_replies
            .pop_front()
            .unwrap_or(Err(IoError::Unsupported))?;
        let n = bytes.len().min(out.len());
        out[..n].copy_from_slice(&bytes[..n]);
        Ok(n)
    }
    fn host(&mut self, op: HostOp<'_>) -> Result<HostDone, HostError> {
        if self.host_log.len() >= IO_LOG_MAX {
            self.host_log.remove(0);
        }
        crate::mem::uncounted(|| self.host_log.push(alloc::format!("{op:?}")));
        self.host_replies
            .pop_front()
            .unwrap_or(Err(HostError::Unsupported))
    }
    fn host_poll(&mut self, app: &str) -> Option<HostEvent> {
        let i = self.host_events.iter().position(|(a, _)| a == app)?;
        self.host_events.remove(i).map(|(_, e)| e)
    }
    fn today(&mut self) -> Option<Date> {
        self.today
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn put(key: &str, v: &[u8]) -> Result<StoreWrite, SaveError> {
        Ok(StoreWrite {
            key: key.to_string(),
            value: Some(v.to_vec()),
        })
    }

    fn commit(
        s: &mut MemoryServices,
        app: &str,
        writes: Vec<Result<StoreWrite, SaveError>>,
    ) -> Result<(), SaveError> {
        s.store_commit(app, &mut writes.into_iter())
    }

    #[test]
    fn a_save_is_all_or_nothing() {
        let mut s = MemoryServices::default();
        assert_eq!(
            commit(&mut s, "a/x", vec![put("k", b"1"), put("j", b"2")]),
            Ok(())
        );
        let before = s.store.clone();
        let bad = [
            (
                vec![put("k", b"9"), Err(SaveError::NoMemory)],
                SaveError::NoMemory,
            ),
            (
                vec![put("k", b"9"), put("j", &[0; STORE_VALUE_MAX + 1])],
                SaveError::TooBig,
            ),
            (
                vec![put("k", b"9"), put(&"n".repeat(STORE_KEY_MAX + 1), b"")],
                SaveError::TooBig,
            ),
        ];
        for (writes, why) in bad {
            assert_eq!(commit(&mut s, "a/x", writes), Err(why));
            assert_eq!(s.store, before);
        }
        s.refuse = Some(SaveError::Failed);
        assert_eq!(
            commit(&mut s, "a/x", vec![put("k", b"9")]),
            Err(SaveError::Failed)
        );
        s.refuse = None;
        s.store_limit = Some(2);
        assert_eq!(
            commit(&mut s, "a/x", vec![put("k", b"99")]),
            Err(SaveError::NoSpace)
        );
        assert_eq!(s.store, before);
    }

    #[test]
    fn apps_do_not_see_each_other_and_a_delete_removes() {
        let mut s = MemoryServices::default();
        commit(&mut s, "a/x", vec![put("k", b"1"), put("k", b"2")]).unwrap();
        commit(&mut s, "a/y", vec![put("k", b"3")]).unwrap();
        assert_eq!(s.store_get("a/x", "k"), Some(b"2".to_vec()));
        assert_eq!(s.store_get("a/y", "k"), Some(b"3".to_vec()));
        let gone = StoreWrite {
            key: "k".to_string(),
            value: None,
        };
        commit(&mut s, "a/x", vec![Ok(gone)]).unwrap();
        assert_eq!(s.store_get("a/x", "k"), None);
        assert_eq!(commit(&mut s, "a/x", vec![]), Ok(()));
    }

    #[test]
    fn io_is_logged_and_answered_as_scripted() {
        let mut s = MemoryServices::default();
        s.io_replies.push_back(Ok(vec![1, 2, 3]));
        s.io_replies.push_back(Err(IoError::NoAck));
        let mut buf = [0u8; 2];
        let op = IoOp::I2c {
            addr: 0x48,
            out: &[7],
        };
        assert_eq!(s.io(op, &mut buf), Ok(2), "cut to the buffer");
        assert_eq!(buf, [1, 2]);
        assert_eq!(s.io(IoOp::Reset, &mut []), Ok(0), "Reset takes no reply");
        assert_eq!(s.io(op, &mut buf), Err(IoError::NoAck));
        assert_eq!(
            s.io(op, &mut buf),
            Err(IoError::Unsupported),
            "no more replies"
        );
        assert_eq!(s.io_log.len(), 4);
        assert_eq!(
            s.io_log[0],
            IoCall::I2c {
                addr: 0x48,
                out: vec![7],
                read: 2
            }
        );
        assert_eq!(s.io_log[1], IoCall::Reset);
        assert_eq!(IoError::NoAck.reason(), "no-ack");
    }

    #[test]
    fn a_target_with_no_store_says_so() {
        struct Plain;
        impl Services for Plain {
            fn load_state(&mut self) -> Option<Vec<u8>> {
                None
            }
            fn save_state(&mut self, _: &[u8]) {}
            fn now_ms(&mut self) -> u64 {
                0
            }
        }
        assert_eq!(Plain.io(IoOp::Reset, &mut []), Err(IoError::Unsupported));
        assert_eq!(
            Plain.io(IoOp::Read { pin: 1 }, &mut [0; 2]),
            Err(IoError::Unsupported)
        );
        assert_eq!(Plain.store_get("a/x", "k"), None);
        let r = Plain.store_commit("a/x", &mut core::iter::empty());
        assert_eq!(r, Err(SaveError::Unsupported));
    }
}
