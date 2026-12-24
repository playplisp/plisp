//! Simulated 5x6 key matrix + encoder pins + a whole simulated device (pins → scanners → editor).
//! Contract: §7.5, §12.4.
//!
//! This is the one path from "a physical key went down" or "the wheel turned" to the editor used
//! by the H3b test harness and by `calc-sim`: keys are held on fake pins and found by
//! `Keypad::scan`, wheel states are driven onto fake A/B/SW pins and decoded by `Encoder::poll`,
//! exactly as on hardware. Nothing here may shortcut around the scanners (the one exception is
//! `inject`, the UART path). no_std + alloc (wasm-ready).
use crate::encoder::Encoder;
use crate::keypad::{COLS, DEBOUNCE_SCANS, KEYMAP, Keypad, ROWS, press_input, release_input};
use crate::pins;
use crate::recognizer::WheelPair;
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec::Vec;
use calc_core::app::AppSound;
use calc_core::eval_service::Evaluator;
use calc_core::services::{PowerState, SaveError, StoreWrite};
use calc_core::shell::{AppFactory, RegisterError, Shell, SoundCue};
use calc_core::view::ShellView;
use calc_core::wheel::{DEBOUNCE_MS, DOUBLE_CLICK_MS, Gesture, Side};
use calc_core::{
    DeviceInfo, Editor, EncoderEvent, Input, Key, MemoryServices, Services, Step, View,
};
use core::cell::{Cell, RefCell};
use core::convert::Infallible;
use embedded_hal::digital::{ErrorType, InputPin, OutputPin};

/// Shared electrical state of the fake matrix: which rows are driven LOW, which key is held.
#[derive(Default)]
pub struct SimMatrix {
    row_low: [Cell<bool>; ROWS],
    held: Cell<Option<(usize, usize)>>,
}

impl SimMatrix {
    /// Hold the key at (row, col), or release everything with `None`.
    pub fn hold(&self, pos: Option<(usize, usize)>) {
        self.held.set(pos);
    }
    /// The key currently held down, if any (for drawing the pressed state).
    pub fn held(&self) -> Option<(usize, usize)> {
        self.held.get()
    }
}

pub struct SimRow(Rc<SimMatrix>, usize);
pub struct SimCol(Rc<SimMatrix>, usize);

impl ErrorType for SimRow {
    type Error = Infallible;
}
impl OutputPin for SimRow {
    fn set_low(&mut self) -> Result<(), Infallible> {
        self.0.row_low[self.1].set(true);
        Ok(())
    }
    fn set_high(&mut self) -> Result<(), Infallible> {
        self.0.row_low[self.1].set(false);
        Ok(())
    }
}
impl ErrorType for SimCol {
    type Error = Infallible;
}
impl InputPin for SimCol {
    fn is_high(&mut self) -> Result<bool, Infallible> {
        self.is_low().map(|l| !l)
    }
    fn is_low(&mut self) -> Result<bool, Infallible> {
        Ok(matches!(self.0.held.get(), Some((r, c)) if c == self.1 && self.0.row_low[r].get()))
    }
}

pub type SimKeypad = Keypad<SimRow, SimCol>;

/// A keypad wired to a fresh fake matrix.
pub fn sim_keypad() -> (Rc<SimMatrix>, SimKeypad) {
    let m = Rc::new(SimMatrix::default());
    let rows = core::array::from_fn(|i| SimRow(m.clone(), i));
    let cols = core::array::from_fn(|i| SimCol(m.clone(), i));
    (m.clone(), Keypad::new(rows, cols))
}

/// Shared electrical state of the simulated encoder: the A, B and switch pin levels.
/// Idle = A high, B high, switch released (pull-ups).
pub struct SimEncoderPins {
    a_high: Cell<bool>,
    b_high: Cell<bool>,
    sw_low: Cell<bool>,
    /// The (A, B) pair before the last change of pair.
    prev_ab: Cell<(bool, bool)>,
}

impl Default for SimEncoderPins {
    fn default() -> Self {
        SimEncoderPins {
            a_high: Cell::new(true),
            b_high: Cell::new(true),
            sw_low: Cell::new(false),
            prev_ab: Cell::new((true, true)),
        }
    }
}

impl SimEncoderPins {
    pub fn a_high(&self) -> bool {
        self.a_high.get()
    }
    pub fn b_high(&self) -> bool {
        self.b_high.get()
    }
    /// True while the push switch is held down.
    pub fn sw_low(&self) -> bool {
        self.sw_low.get()
    }
    /// Drive the pins directly (for frame-paced UIs and tests that hand-craft edge sequences).
    pub fn set(&self, a_high: bool, b_high: bool, sw_low: bool) {
        if (self.a_high.get(), self.b_high.get()) != (a_high, b_high) {
            self.prev_ab.set((self.a_high.get(), self.b_high.get()));
        }
        self.a_high.set(a_high);
        self.b_high.set(b_high);
        self.sw_low.set(sw_low);
    }
    /// The (A, B) pair held before the last change of pair.
    pub fn previous_ab(&self) -> (bool, bool) {
        self.prev_ab.get()
    }
    /// Level of a GPIO by its number in `pins` (`ENC_A`, `ENC_B`, `ENC_SW`); `None` for any other pin.
    pub fn gpio_is_high(&self, gpio: u8) -> Option<bool> {
        match gpio {
            pins::ENC_A => Some(self.a_high()),
            pins::ENC_B => Some(self.b_high()),
            pins::ENC_SW => Some(!self.sw_low()),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum EncPin {
    A,
    B,
    Sw,
}
pub struct SimEncPin(Rc<SimEncoderPins>, EncPin);

impl ErrorType for SimEncPin {
    type Error = Infallible;
}
impl InputPin for SimEncPin {
    fn is_high(&mut self) -> Result<bool, Infallible> {
        Ok(match self.1 {
            EncPin::A => self.0.a_high(),
            EncPin::B => self.0.b_high(),
            EncPin::Sw => !self.0.sw_low(),
        })
    }
    fn is_low(&mut self) -> Result<bool, Infallible> {
        self.is_high().map(|h| !h)
    }
}

pub type SimEncoder = Encoder<SimEncPin, SimEncPin, SimEncPin>;

/// An encoder wired to fresh fake pins (idle: A, B high, switch up).
pub fn sim_encoder() -> (Rc<SimEncoderPins>, SimEncoder) {
    let p = Rc::new(SimEncoderPins::default());
    let enc = Encoder::new(
        SimEncPin(p.clone(), EncPin::A),
        SimEncPin(p.clone(), EncPin::B),
        SimEncPin(p.clone(), EncPin::Sw),
    );
    (p, enc)
}

/// (A, B) levels of one clockwise detent after the idle state 11 (A leads B).
pub const CW_STATES: [(bool, bool); 4] =
    [(false, true), (false, false), (true, false), (true, true)];
/// (A, B) levels of one counter-clockwise detent after the idle state 11.
pub const CCW_STATES: [(bool, bool); 4] =
    [(true, false), (false, false), (false, true), (true, true)];

/// Where `key` sits on the keypad, if it is on it at all.
pub fn position_of(key: Key) -> Option<(usize, usize)> {
    (0..ROWS)
        .flat_map(|r| (0..COLS).map(move |c| (r, c)))
        .find(|&(r, c)| KEYMAP[r][c] == Some(key))
}

/// Scans a tap takes: held for `DEBOUNCE_SCANS + 1`, released for `DEBOUNCE_SCANS + 1`.
pub const TAP_SCANS: usize = 2 * (DEBOUNCE_SCANS as usize + 1);

/// Hold the key at `pos` for DEBOUNCE_SCANS+1 scans, release for DEBOUNCE_SCANS+1 scans, and
/// return every key the scanner reported.
pub fn tap(m: &SimMatrix, pad: &mut SimKeypad, pos: (usize, usize)) -> Vec<Key> {
    let n = DEBOUNCE_SCANS as usize + 1;
    let mut out = Vec::new();
    m.hold(Some(pos));
    out.extend((0..n).filter_map(|_| pad.scan()));
    m.hold(None);
    out.extend((0..n).filter_map(|_| pad.scan()));
    out
}

/// The cancel poll of a simulated long evaluation (A4, §15.9 rule 2).
type CancelHook = Rc<dyn Fn() -> bool>;

/// What the clones of one `SharedServices` share besides the store: the device facts for About
/// and the cancel hook.
#[derive(Default)]
pub struct SimExtras {
    info: RefCell<DeviceInfo>,
    cancel: RefCell<Option<CancelHook>>,
    /// The owner pads and the scripted bus devices (WS-CL-21).
    io: RefCell<crate::sim_io::SimIo>,
    /// The files the host gives each app, by app id and file name (`FileRead`): a book for Reader.
    files: RefCell<alloc::collections::BTreeMap<(alloc::string::String, alloc::string::String), Vec<u8>>>,
}

/// A `Services` over a shared `MemoryServices`: the store and the clock live outside the editor,
/// so they survive an editor rebuild (the simulated power cycle, R§16). Clones share the store,
/// the device facts and the cancel hook (one `Services` per target, §15.9 rule 9).
#[derive(Clone, Default)]
pub struct SharedServices(pub Rc<RefCell<MemoryServices>>, pub Rc<SimExtras>);

impl SharedServices {
    pub fn new(inner: MemoryServices) -> Self {
        SharedServices(Rc::new(RefCell::new(inner)), Rc::default())
    }

    /// Give `app` a read-only file `name` (its `[:file/read]` finds it): the simulator's stand-in for the files a
    /// device keeps in the app's folder. Replaces a file of the same name.
    pub fn set_app_file(&self, app: &str, name: &str, bytes: Vec<u8>) {
        self.1.files.borrow_mut().insert((app.into(), name.into()), bytes);
    }

    /// Remove every file given to `app` (a new book replaces the old one whole).
    pub fn clear_app_files(&self, app: &str) {
        self.1.files.borrow_mut().retain(|(a, _), _| a != app);
    }

    /// The owner pad on `pin` as the app left it (`None`: not a pad apps may use).
    pub fn io_pad(&self, pin: u8) -> Option<crate::sim_io::Pad> {
        self.1.io.borrow().pad(pin)
    }

    /// Plug add-on part `id` into the bus at `addr` (`None`: its default). Returns the address
    /// (PART1, `crate::sim_parts`; the tray and the embed call it).
    pub fn plug_part(&self, id: &str, addr: Option<u8>) -> Result<u8, crate::sim_parts::PlugError> {
        self.1.io.borrow_mut().parts().plug(id, addr)
    }

    /// Unplug the part at `addr`. False if none was there.
    pub fn unplug_part(&self, addr: u8) -> bool {
        self.1.io.borrow_mut().parts().unplug(addr)
    }

    /// The world changed (the phone moved, a tray slider): every plugged part hears it.
    pub fn part_input(&self, ev: &crate::sim_parts::PartInput) {
        self.1.io.borrow_mut().parts().input(ev);
    }

    /// The plugged parts: id, address and what each card draws.
    pub fn part_views(&self) -> Vec<(&'static str, u8, crate::sim_parts::PartView)> {
        self.1.io.borrow_mut().parts().views()
    }
}

impl Services for SharedServices {
    fn load_state(&mut self) -> Option<Vec<u8>> {
        self.0.borrow_mut().load_state()
    }
    fn save_state(&mut self, bytes: &[u8]) {
        self.0.borrow_mut().save_state(bytes);
    }
    fn now_ms(&mut self) -> u64 {
        self.0.borrow_mut().now_ms()
    }
    fn pref_get(&mut self, key: &str) -> Option<u32> {
        self.0.borrow_mut().pref_get(key)
    }
    fn pref_set(&mut self, key: &str, value: u32) {
        self.0.borrow_mut().pref_set(key, value);
    }
    fn cancel_requested(&mut self) -> bool {
        let hook = self.1.cancel.borrow().clone();
        hook.is_some_and(|h| h())
    }
    fn device_info(&mut self) -> DeviceInfo {
        self.1.info.borrow().clone()
    }
    fn power(&mut self) -> Option<PowerState> {
        self.0.borrow_mut().power()
    }
    fn store_get(&mut self, app: &str, key: &str) -> Option<Vec<u8>> {
        self.0.borrow_mut().store_get(app, key)
    }
    fn host(
        &mut self,
        op: calc_core::services::HostOp<'_>,
    ) -> Result<calc_core::services::HostDone, calc_core::services::HostError> {
        use calc_core::services::{HostDone, HostError, HostOp};
        match op {
            // The host's own buffer is storage, not the app's heap.
            HostOp::FileRead { app, name } => calc_core::mem::uncounted(|| {
                let key = (app.into(), name.into());
                self.1.files.borrow().get(&key).cloned().map(HostDone::Data).ok_or(HostError::NoSuch)
            }),
            _ => Err(HostError::Unsupported),
        }
    }
    fn store_commit(
        &mut self,
        app: &str,
        writes: &mut dyn Iterator<Item = Result<StoreWrite, SaveError>>,
    ) -> Result<(), SaveError> {
        self.0.borrow_mut().store_commit(app, writes)
    }
    fn io(
        &mut self,
        op: calc_core::services::IoOp<'_>,
        out: &mut [u8],
    ) -> Result<usize, calc_core::services::IoError> {
        // The pads of the calc board, as its firmware checks them (CADR-0137 decision 4): an app
        // author tries a pad app here before they solder. The parts see device time first.
        let now = self.0.borrow_mut().now_ms();
        let mut io = self.1.io.borrow_mut();
        io.parts().tick(now);
        io.io(op, out)
    }
}

/// The wheel recognizer plus the gestures it produced while the shell could not take them (a
/// long evaluation polling for cancel).
struct WheelPipe {
    rec: WheelPair,
    deferred: Vec<(Gesture, Side)>,
}

fn of_side(side: Side) -> impl Fn(Gesture) -> (Gesture, Side) {
    move |g| (g, side)
}

/// Simulated device time one cancel poll (every 256 eval steps) stands for by default: an
/// evaluation takes time on the device, and the sim's does not, so each poll advances the clock.
pub const EVAL_POLL_MS: u64 = 25;
const GESTURE_LOG_CAP: usize = 512;

/// A whole simulated calculator: fake matrix + encoder pins → scanners → editor.
pub struct SimDevice {
    matrix: Rc<SimMatrix>,
    pad: SimKeypad,
    /// The encoder pins of each wheel, as corrected (`corrected`); indexed by `Side::index`.
    enc_pins: [Rc<SimEncoderPins>; 2],
    pipe: Rc<RefCell<WheelPipe>>,
    shell: Shell,
    store: SharedServices,
    /// Every gesture the shell was given, oldest first (capped).
    gesture_log: Vec<(Gesture, Side)>,
    /// Device time of the last wheel pin change (for "is the wheel busy").
    last_wheel_ms: Option<u64>,
    /// Device time per cancel poll while an evaluation runs.
    eval_poll_ms: Rc<core::cell::Cell<u64>>,
    /// How many cold boots `cold_boot` has started (the P3 hook, see there).
    boots: u32,
    /// The Calculator is this app instead of the Rust one (CLC1-T8).
    calc: Option<AppFactory>,
    /// Installed apps (`register_app`), registered again after each power cycle.
    installed: Vec<(calc_core::app::AppId, AppFactory)>,
}

impl Default for SimDevice {
    fn default() -> Self {
        Self::new()
    }
}

impl SimDevice {
    pub fn new() -> Self {
        Self::with_store(MemoryServices::default())
    }

    /// A device whose store starts as `store` (e.g. snapshot bytes restored from the browser).
    pub fn with_store(store: MemoryServices) -> Self {
        Self::with_calculator(store, None)
    }

    /// With `calc` as the Calculator (CLC1-T8): the shell runs its evaluations, and may unload it.
    pub fn with_calculator(store: MemoryServices, calc: Option<AppFactory>) -> Self {
        let (matrix, pad) = sim_keypad();
        let store = SharedServices::new(store);
        let mut dev = SimDevice {
            matrix,
            pad,
            enc_pins: Default::default(),
            pipe: Rc::new(RefCell::new(WheelPipe {
                rec: WheelPair::new(false),
                deferred: Vec::new(),
            })),
            shell: new_shell(&store, calc),
            store,
            calc,
            gesture_log: Vec::new(),
            last_wheel_ms: None,
            eval_poll_ms: Rc::new(core::cell::Cell::new(EVAL_POLL_MS)),
            boots: 0,
            installed: Vec::new(),
        };
        dev.wire_wheel();
        dev
    }

    /// Device time one cancel poll of a running evaluation stands for (default `EVAL_POLL_MS`).
    pub fn set_eval_poll_ms(&mut self, ms: u64) {
        self.eval_poll_ms.set(ms);
    }

    /// Fresh pins and recognizer, and the cancel hook that polls them (A4).
    fn wire_wheel(&mut self) {
        let pins: [Rc<SimEncoderPins>; 2] = Default::default();
        let pipe = Rc::new(RefCell::new(WheelPipe {
            rec: WheelPair::new(self.shell.uses_double_click()),
            deferred: Vec::new(),
        }));
        let (hp, hm, hpipe) = (pins.clone(), self.store.0.clone(), pipe.clone());
        let poll_ms = self.eval_poll_ms.clone();
        let hook: CancelHook = Rc::new(move || {
            let (Ok(mut p), Ok(mut m)) = (hpipe.try_borrow_mut(), hm.try_borrow_mut()) else {
                return false;
            };
            // Time only needs to pass while the rim is down (a long press is the one thing that
            // can cancel); otherwise the evaluation costs no device time and nothing is sampled.
            if !hp.iter().any(|p| p.sw_low()) {
                return false;
            }
            m.tick(poll_ms.get());
            let mut long = false;
            for side in Side::ALL {
                let hp = &hp[side.index()];
                let g = p
                    .rec
                    .step(side, m.now, hp.a_high(), hp.b_high(), hp.sw_low());
                long |= g.contains(&Gesture::LongPress) && p.rec.is_active(side);
                p.deferred.extend(g.into_iter().map(of_side(side)));
            }
            long
        });
        *self.store.1.cancel.borrow_mut() = Some(hook);
        self.enc_pins = pins;
        self.pipe = pipe;
    }

    /// The simulated power cycle (R§16): drop the editor and build a new one on the same store
    /// and clock, so it starts from whatever was last saved. Pins and scanners are rebuilt too
    /// (a real power cycle resets debounce state); the clock keeps running.
    pub fn power_cycle(&mut self) {
        let (matrix, pad) = sim_keypad();
        self.matrix = matrix;
        self.pad = pad;
        self.shell = new_shell(&self.store, self.calc);
        for (_, make) in self.installed.clone() {
            // Each was valid when `register_app` accepted it, and the new shell is empty of them.
            let _ = self.shell.register(make);
        }
        self.wire_wheel();
        self.last_wheel_ms = None;
    }

    /// Install an app (a baked Clojure app such as Snake): it joins the menu after the
    /// Calculator and stays across power cycles. The shell's rules apply (no `system/` id, no
    /// duplicate).
    pub fn register_app(&mut self, make: AppFactory) -> Result<(), RegisterError> {
        self.shell.register(make)?;
        self.installed.push((make().id(), make));
        // The recognizer must know whether the new menu uses double clicks.
        self.wire_wheel();
        Ok(())
    }

    /// Join this calculator to a link, or take it off (CADR-0182; `Shell::set_link`). The host carries the frames.
    pub fn set_link(&mut self, link: Option<calc_core::link::Link>) {
        self.shell.set_link(link);
    }

    /// End the resident non-Calculator app (`Shell::evict_resident`).
    pub fn evict_resident(&mut self) {
        let mut svc = self.store.clone();
        self.shell.evict_resident(&mut svc);
    }

    /// Put an app in front at once, with no menu and no animation (`Shell::show_app`).
    pub fn show_app(&mut self, id: calc_core::app::AppId, side: calc_core::wheel::Side) -> bool {
        let mut svc = self.store.clone();
        self.shell.show_app(id, side, &mut svc)
    }

    /// Remove an installed app (`Shell::unregister`): it leaves the menu and is not registered
    /// again after a power cycle. False if no installed app has this id.
    pub fn unregister_app(&mut self, id: calc_core::app::AppId) -> bool {
        let mut svc = self.store.clone();
        if !self.shell.unregister(id, &mut svc) {
            return false;
        }
        self.installed.retain(|(i, _)| *i != id);
        self.wire_wheel();
        true
    }

    /// Start the cold-boot animation (§16.3): page load or the Power cycle button, never a wake
    /// from OFF. `power_cycle` itself does NOT boot (shared transcripts and H3b stay instant):
    /// the UI calls `power_cycle` then `cold_boot`; the transcript token `BOOT` maps here.
    pub fn cold_boot(&mut self) {
        self.boots += 1;
        let mut svc = self.store.clone();
        self.shell.boot(&mut svc);
    }

    /// The picture the next `cold_boot` shows, from a raw random byte (CADR-0108). Never called by a
    /// transcript, so those stay on picture 0.
    pub fn set_boot_art(&mut self, pick: u8) {
        self.shell.set_boot_art(pick);
    }

    /// How many times `cold_boot` was called.
    pub fn boot_count(&self) -> u32 {
        self.boots
    }

    /// Set what `Services::power()` reports (`None` = no battery information). The transcript
    /// tokens and calc-sim's battery model go through this; the shell sees it at its next tick.
    pub fn set_power(&mut self, p: Option<PowerState>) {
        self.store.0.borrow_mut().power = p;
    }

    /// What `Services::power()` currently reports.
    pub fn power(&self) -> Option<PowerState> {
        self.store.0.borrow().power
    }

    /// Direct setter, not the `PLUG` token (which goes through `Step::power_after` in
    /// `gesture_or_wait` and always reports charging): USB present, charging unless the level
    /// is 100.
    pub fn plug(&mut self) {
        let mut p = self.power().unwrap_or_default();
        p.plugged = true;
        p.charging = p.level_pct < 100;
        self.set_power(Some(p));
    }

    /// Direct setter (the `UNPLUG` token goes through `Step::power_after`): USB gone, not
    /// charging.
    pub fn unplug(&mut self) {
        let mut p = self.power().unwrap_or_default();
        p.plugged = false;
        p.charging = false;
        self.set_power(Some(p));
    }

    /// Direct setter (the `BATTERY<n>` token goes through `Step::power_after`, which leaves the
    /// plug and charging flags alone): level `n` % (clamped to 100); here charging is recomputed
    /// from the plug and the level.
    pub fn set_battery(&mut self, level_pct: u8) {
        let mut p = self.power().unwrap_or_default();
        p.level_pct = level_pct.min(100);
        p.charging = p.plugged && p.level_pct < 100;
        self.set_power(Some(p));
    }

    /// Direct setter, same result as the `FULL` token: plugged, charge finished, level 100.
    pub fn set_full(&mut self) {
        self.set_power(Some(PowerState {
            level_pct: 100,
            plugged: true,
            charging: false,
        }));
    }

    /// A handle to the shared `Services` (what the Editor and the shell hold).
    pub fn services(&self) -> SharedServices {
        self.store.clone()
    }

    /// Set the facts About shows (model, versions, build hash). Survives power cycles.
    pub fn set_device_info(&mut self, info: DeviceInfo) {
        *self.store.1.info.borrow_mut() = info;
    }

    /// The preferences saved so far.
    pub fn prefs(&self) -> alloc::collections::BTreeMap<alloc::string::String, u32> {
        self.store.0.borrow().prefs.clone()
    }

    /// Move the clock forward `ms` and let everything see it: the recognizer's time-outs (hold
    /// charge, long press, a deferred click), the frame's batched turn, then the shell tick
    /// (auto-off, the input cue, animation frames).
    pub fn advance_ms(&mut self, ms: u64) {
        self.store.0.borrow_mut().tick(ms);
        let now = self.now_ms();
        let mut all = Vec::new();
        for side in Side::ALL {
            let g = self.pipe.borrow_mut().rec.poll(side, now);
            all.extend(g.into_iter().map(of_side(side)));
        }
        self.deliver(all);
        self.end_frame();
        let mut svc = self.store.clone();
        self.shell.tick(&mut svc);
    }

    /// Hand gestures to the shell (flushing any the cancel poll deferred), log them, and keep the
    /// recognizer's double-click mode in step with the focused app (§15.2).
    fn deliver(&mut self, gestures: Vec<(Gesture, Side)>) {
        let mut all = core::mem::take(&mut self.pipe.borrow_mut().deferred);
        all.extend(gestures);
        for (g, side) in all {
            self.gesture_log.push((g, side));
            if self.gesture_log.len() > GESTURE_LOG_CAP {
                self.gesture_log.remove(0);
            }
            let mut svc = self.store.clone();
            self.shell.gesture(g, side, &mut svc);
        }
        self.sync_mode();
    }

    fn sync_mode(&mut self) {
        let dc = self.shell.uses_double_click();
        self.pipe.borrow_mut().rec.set_uses_double_click(dc);
    }

    /// `Shell::input`, then whatever the cancel poll deferred during it (a long evaluation).
    fn shell_input(&mut self, i: Input) {
        let mut svc = self.store.clone();
        self.shell.input(i, &mut svc);
        self.deliver(Vec::new());
    }

    /// Sample one wheel's pins at the current time and give its recognizer the result.
    fn pump_pins(&mut self, side: Side) {
        let now = self.now_ms();
        self.last_wheel_ms = Some(now);
        let p = &self.enc_pins[side.index()];
        let g = self
            .pipe
            .borrow_mut()
            .rec
            .step(side, now, p.a_high(), p.b_high(), p.sw_low());
        self.deliver(g.into_iter().map(of_side(side)).collect());
    }

    /// The frame ends: each wheel's detents since the last frame reach the shell as one `Turn(n)`,
    /// left first.
    pub fn end_frame(&mut self) {
        let turns: Vec<_> = self.pipe.borrow_mut().rec.end_frame().collect();
        for t in turns {
            self.deliver(alloc::vec![t]);
        }
    }

    /// Every gesture the shell was given since the log was last taken (oldest first), of either
    /// wheel.
    pub fn take_gesture_log(&mut self) -> Vec<Gesture> {
        let log = self.take_sided_gesture_log();
        log.into_iter().map(|(g, _)| g).collect()
    }

    /// `take_gesture_log`, with the wheel of each.
    pub fn take_sided_gesture_log(&mut self) -> Vec<(Gesture, Side)> {
        core::mem::take(&mut self.gesture_log)
    }

    /// The shell's queued sound cues, oldest first, drained (CONTRACTS §19.12). calc-sim calls it
    /// each frame and turns the cues into `calc-audio` system sounds.
    pub fn take_sound_cues(&mut self) -> Vec<SoundCue> {
        self.shell.take_sound_cues()
    }

    /// The front app's newest sound (`Shell::take_app_sound`). calc-sim calls it each frame.
    pub fn take_app_sound(&mut self) -> Option<AppSound> {
        self.shell.take_app_sound()
    }

    /// True while the wheel needs the frame clock: the rim is down, or it moved lately (a
    /// double-click window or a deferred click may still fire).
    pub fn wheel_busy(&self) -> bool {
        self.enc_pins.iter().any(|p| p.sw_low())
            || self
                .last_wheel_ms
                .is_some_and(|t| self.now_ms().saturating_sub(t) < 700)
    }

    /// True while a frame of the shell can still change what is on screen.
    pub fn animating(&self) -> bool {
        use calc_core::view::ShellView as S;
        // The nearly-dead battery glyph flashes (§16.2): it needs frames to be seen.
        let flashing = !self.view().off
            && self
                .shell
                .status()
                .battery
                .is_some_and(|b| b.low && b.step == calc_core::view::BatteryStep::Empty);
        if flashing {
            return true;
        }
        let moving = match self.shell.view() {
            S::Transition { .. } | S::Boot { .. } => true,
            S::Menu(m) => {
                m.motion.list_dy != 0
                    || m.motion.bumper.is_some()
                    || m.motion.needle_x != 0
                    || m.motion.press_sink != 0
                    || m.hold_charge.is_some()
            }
            // A foreground app that wants ticks (a game's `:frames`) animates too: no special
            // case for any app (CADR-0066 Decision 3).
            S::App {
                hold_charge,
                press_sink,
                ..
            } => {
                hold_charge.is_some() || press_sink != 0 || {
                    // Due within a frame (a game's `:frames`); a timer far off waits.
                    let now = self.store.0.borrow().now;
                    self.shell
                        .app_next_wake_ms(now)
                        .is_some_and(|t| t <= now.saturating_add(calc_core::wheel::FRAME_MS))
                }
            }
        };
        // Boot and the three power animations (§16) run at 20 fps; the power ones are status
        // overlays, so they count in every view.
        moving || self.shell.status().power_anim.is_some() || self.wheel_busy()
    }

    /// The right wheel's switch goes down (mouse down, Tab down): pins first, then the recognizer.
    pub fn wheel_down(&mut self) {
        self.wheel_down_on(Side::Right);
    }

    /// The right wheel's switch comes up.
    pub fn wheel_up(&mut self) {
        self.wheel_up_on(Side::Right);
    }

    /// `wheel_down` of either wheel.
    pub fn wheel_down_on(&mut self, side: Side) {
        self.set_switch(side, true);
    }

    /// `wheel_up` of either wheel.
    pub fn wheel_up_on(&mut self, side: Side) {
        self.set_switch(side, false);
    }

    fn set_switch(&mut self, side: Side, low: bool) {
        let p = &self.enc_pins[side.index()];
        let (a, b) = (p.a_high(), p.b_high());
        p.set(a, b, low);
        self.pump_pins(side);
    }

    /// One detent on the right wheel's pins (`Cw` = `Turn(+1)`, toward the top); the turn reaches the shell at
    /// `end_frame`, batched with the frame's other detents. `Press` is not a detent: use
    /// `wheel_down` / `wheel_up`.
    pub fn wheel_detent(&mut self, ev: EncoderEvent) {
        self.wheel_detent_on(Side::Right, ev);
    }

    /// `wheel_detent` of either wheel: `Cw` is toward the top on both.
    pub fn wheel_detent_on(&mut self, side: Side, ev: EncoderEvent) {
        let pins = self.enc_pins[side.index()].clone();
        let states = match ev {
            EncoderEvent::Cw => CW_STATES,
            EncoderEvent::Ccw => CCW_STATES,
            EncoderEvent::Press => return,
        };
        let sw = pins.sw_low();
        let here = (pins.a_high(), pins.b_high());
        // A UI may have left the pins mid-detent. Settle at rest first, along valid one-bit
        // steps back the way they came, so this call is exactly one detent.
        if here == (false, false) {
            let via = match pins.previous_ab() {
                v @ ((false, true) | (true, false)) => v,
                _ => (false, true),
            };
            pins.set(via.0, via.1, sw);
            self.pump_pins(side);
        }
        if here != (true, true) {
            pins.set(true, true, sw);
            self.pump_pins(side);
        }
        for (a, b) in states {
            pins.set(a, b, pins.sw_low());
            self.pump_pins(side);
        }
    }

    /// Turn the demo of the app in front on or off (`Shell::set_demo`, CADR-0105).
    pub fn set_demo(&mut self, on: bool) -> bool {
        let mut svc = self.store.clone();
        self.shell.set_demo(on, &mut svc)
    }

    /// True while the app in front plays its demo.
    pub fn demo_on(&self) -> bool {
        self.shell.demo_on()
    }

    /// Show the Calculator at `size` without saving it (`Shell::set_text_size`).
    pub fn set_text_size(&mut self, size: calc_core::view::TextSize) {
        self.shell.set_text_size(size);
    }

    /// The Calculator's text size now.
    pub fn text_size(&self) -> calc_core::view::TextSize {
        self.shell.text_size()
    }

    /// Whether this host shows "SHIFT 0 mutes" once (`Shell::set_mute_hint`).
    pub fn set_mute_hint(&mut self, on: bool) {
        self.shell.set_mute_hint(on);
    }

    /// Set the idle time before auto-off (tests use a short one).
    pub fn set_auto_off_ms(&mut self, ms: u64) {
        self.shell.set_auto_off_ms(ms);
    }

    /// The saved snapshot bytes, if any save has happened.
    pub fn saved_bytes(&self) -> Option<Vec<u8>> {
        self.store.0.borrow().saved.clone()
    }

    /// How many times the editor has saved.
    pub fn save_count(&self) -> usize {
        self.store.0.borrow().saves
    }

    /// The simulated clock, ms.
    pub fn now_ms(&self) -> u64 {
        self.store.0.borrow().now
    }

    /// One scan tick: scan the keypad and hand every key event to the shell, then sample the
    /// encoder pins into the recognizer (its gestures reach the shell). Returns the key inputs;
    /// wheel gestures are in `take_gesture_log`. This is the only place events enter the shell
    /// from the pins.
    pub fn scan_events(&mut self) -> Vec<Input> {
        let mut out = Vec::new();
        if let Some(k) = self.pad.scan() {
            out.push(press_input(k));
        }
        while let Some(k) = self.pad.take_release() {
            out.extend(release_input(k));
        }
        for i in &out {
            self.shell_input(*i);
        }
        for side in Side::ALL {
            self.pump_pins(side);
        }
        out
    }

    /// One gesture of the right wheel straight into the shell (H3b menu transcripts: `LONG`, `CLICK`, ...).
    /// The pin path is `wheel_down` / `wheel_up` / `wheel_detent`.
    pub fn gesture(&mut self, g: Gesture) {
        self.gesture_on(g, Side::Right);
    }

    /// `gesture` of either wheel.
    pub fn gesture_on(&mut self, g: Gesture, side: Side) {
        self.deliver(alloc::vec![(g, side)]);
    }

    /// One transcript step: an input by the pin path, a gesture into the shell, or simulated time.
    pub fn gesture_or_wait(&mut self, step: Step) -> Option<Input> {
        match step {
            Step::Gesture(g, side) => self.gesture_on(g, side),
            Step::Wait(ms) => self.advance_ms(ms),
            Step::Input(i) => return Some(i),
            Step::Boot => self.cold_boot(),
            s if s.is_power() => {
                // The first power fact is the shell's baseline (no animation): install one and
                // let the shell see it before the step changes it.
                if self.power().is_none() {
                    self.set_power(Some(Step::power_baseline()));
                    self.advance_ms(0);
                }
                let cur = self.power().unwrap_or(Step::power_baseline());
                self.set_power(s.power_after(cur));
            }
            _ => {}
        }
        None
    }

    pub fn shell(&self) -> &Shell {
        &self.shell
    }

    /// The whole screen: Calculator, menu or app.
    pub fn shell_view(&self) -> ShellView<'_> {
        self.shell.view()
    }

    /// Press and release the physical key at (row, col). Every key the scanner reports goes to
    /// the editor; they are also returned. Spares report nothing.
    pub fn tap_at(&mut self, pos: (usize, usize)) -> Vec<Key> {
        let n = DEBOUNCE_SCANS as usize + 1;
        let mut keys = Vec::new();
        self.matrix.hold(Some(pos));
        for _ in 0..n {
            keys.extend(self.scan());
        }
        self.matrix.hold(None);
        for _ in 0..n {
            keys.extend(self.scan());
        }
        keys
    }

    /// Press the physical key that produces `key`. Returns `None` (and does nothing) when no key
    /// on the keypad produces it.
    pub fn tap_key(&mut self, key: Key) -> Option<Vec<Key>> {
        position_of(key).map(|pos| self.tap_at(pos))
    }

    /// Serial injection: hand `c` to the editor as `Input::Text` without the keypad, as the
    /// firmware does with a UART RX char (§7.4, §11.6). For input the pad cannot type (letters,
    /// `[ ]`). Use `tap_key` for any key that IS on the keypad.
    pub fn inject(&mut self, c: char) {
        self.shell_input(Input::Text(c));
    }

    /// `rotate_events`, discarding the report. The contract shape (§12.4).
    pub fn rotate(&mut self, ev: EncoderEvent) {
        self.rotate_events(ev);
    }

    /// `press_encoder_events`, discarding the report. The contract shape (§12.4).
    pub fn press_encoder(&mut self) {
        self.press_encoder_events();
    }

    /// One whole thumbwheel detent through the pins and the recognizer, delivered at once (one
    /// frame): `Cw` = `Turn(+1)`. `Press` is `press_encoder_events()`. Returns the gestures the
    /// shell was given.
    pub fn rotate_events(&mut self, ev: EncoderEvent) -> Vec<Gesture> {
        if ev == EncoderEvent::Press {
            return self.press_encoder_events();
        }
        let mark = self.gesture_log.len();
        self.wheel_detent(ev);
        self.end_frame();
        self.log_since(mark)
    }

    /// A whole click through the pins and the recognizer: the switch is held 60 ms, released, and
    /// the double-click window (when the app uses it) runs out, so the `Click` has arrived when
    /// this returns. Advances device time. Returns the gestures the shell was given.
    pub fn press_encoder_events(&mut self) -> Vec<Gesture> {
        let mark = self.gesture_log.len();
        self.wheel_down();
        self.advance_ms(60);
        self.wheel_up();
        self.advance_ms(DOUBLE_CLICK_MS + 2 * DEBOUNCE_MS);
        self.log_since(mark)
    }

    fn log_since(&self, mark: usize) -> Vec<Gesture> {
        // The log is capped: a mark can be past the end after trimming.
        let log = &self.gesture_log[mark.min(self.gesture_log.len())..];
        log.iter().map(|(g, _)| *g).collect()
    }

    /// One scan with whatever the matrix and encoder pins currently hold; for frame-paced UIs that
    /// hold a key down across frames via `matrix().hold(..)`. Encoder events reach the editor too.
    /// Returns the key the keypad reported, if any (use `scan_events` to see encoder events).
    pub fn scan(&mut self) -> Option<Key> {
        self.scan_events().into_iter().find_map(|i| match i {
            Input::Key(k) | Input::KeyDown(k) => Some(k),
            _ => None,
        })
    }

    /// Hold the key at `pos` down for `ms` of simulated time (the clock advances in one step,
    /// the editor ticks), then release it. Every scan goes through the keypad scanner. A C held
    /// for `HOLD_OFF_MS` turns the device off; the release afterwards does nothing.
    pub fn hold_at(&mut self, pos: (usize, usize), ms: u64) {
        self.key_down_at(pos);
        self.advance_ms(ms);
        self.key_up();
    }

    /// Press the key at `pos` and keep it down (the debounce scans run now); for frame-paced UIs
    /// that release it later with `key_up`.
    pub fn key_down_at(&mut self, pos: (usize, usize)) {
        self.matrix.hold(Some(pos));
        for _ in 0..=DEBOUNCE_SCANS {
            self.scan();
        }
    }

    /// `key_down_at` for the physical key that produces `key`; `None` when no key produces it.
    pub fn key_down(&mut self, key: Key) -> Option<()> {
        position_of(key).map(|pos| self.key_down_at(pos))
    }

    /// Release whatever `key_down_at` pressed (the debounce scans run now).
    pub fn key_up(&mut self) {
        self.matrix.hold(None);
        for _ in 0..=DEBOUNCE_SCANS {
            self.scan();
        }
    }

    /// `hold_at` for the physical key that produces `key`; `None` when no key produces it.
    pub fn hold_key(&mut self, key: Key, ms: u64) -> Option<()> {
        position_of(key).map(|pos| self.hold_at(pos, ms))
    }

    pub fn matrix(&self) -> &SimMatrix {
        &self.matrix
    }

    /// The simulated encoder pins (A, B, switch), for drawing the thumbwheel state or driving
    /// it by hand together with `scan_events`.
    pub fn encoder_pins(&self) -> &SimEncoderPins {
        self.encoder_pins_on(Side::Right)
    }

    /// `encoder_pins` of either wheel.
    pub fn encoder_pins_on(&self, side: Side) -> &SimEncoderPins {
        &self.enc_pins[side.index()]
    }

    pub fn view(&self) -> View<'_> {
        View {
            off: self.shell.is_off(),
            ..self.shell.calculator_view().unwrap_or_default()
        }
    }
}

impl SimDevice {
    /// How many entries the Calculator has evaluated since it was built.
    pub fn eval_count(&self) -> usize {
        match self.shell.evaluator() {
            Some(e) => e.runs(),
            None => self.shell.editor().eval_count(),
        }
    }
}

fn new_shell(store: &SharedServices, calc: Option<AppFactory>) -> Shell {
    let Some(make) = calc else {
        return Shell::standard(Editor::with_services(Box::new(store.clone())));
    };
    let (c, b, mut svc) = (store.clone(), store.clone(), store.clone());
    let cancel = move || c.clone().cancel_requested();
    let busy = move || b.clone().busy();
    crate::calc_app::bring_over(&mut svc);
    let mut sh = Shell::with_calculator(make());
    sh.set_evaluator(
        Evaluator::new(calc_core::Gc::new(cancel), calc_core::Gc::new(busy)),
        &mut svc,
    );
    sh.set_calculator_factory(make);
    sh.start_calculator(&mut svc);
    sh
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_app_reads_the_files_the_simulator_gave_it() {
        use calc_core::services::{HostDone, HostError, HostOp, Services};
        let mut svc = SharedServices::new(calc_core::MemoryServices::default());
        let read = |svc: &mut SharedServices, app, name| svc.host(HostOp::FileRead { app, name });
        assert_eq!(read(&mut svc, "user/reader", "book.idx"), Err(HostError::NoSuch));
        svc.set_app_file("user/reader", "book.idx", b"plbook 1".to_vec());
        assert_eq!(read(&mut svc, "user/reader", "book.idx"), Ok(HostDone::Data(b"plbook 1".to_vec())));
        assert_eq!(read(&mut svc, "user/other", "book.idx"), Err(HostError::NoSuch), "files belong to one app");
        svc.clear_app_files("user/reader");
        assert_eq!(read(&mut svc, "user/reader", "book.idx"), Err(HostError::NoSuch));
        assert_eq!(svc.host(HostOp::FileExport { app: "a", name: "b" }), Err(HostError::Unsupported));
    }

    use super::*;
    use alloc::vec;

    #[test]
    fn power_is_none_until_set_and_setters_follow_the_tokens() {
        let mut d = SimDevice::new();
        assert_eq!(d.services().power(), None);
        d.set_battery(60);
        assert_eq!(
            d.power(),
            Some(PowerState {
                level_pct: 60,
                plugged: false,
                charging: false
            })
        );
        d.plug();
        assert_eq!(
            d.services().power(),
            Some(PowerState {
                level_pct: 60,
                plugged: true,
                charging: true
            })
        );
        d.set_battery(250);
        assert_eq!(d.power().unwrap().level_pct, 100);
        assert!(!d.power().unwrap().charging, "100 % plugged: not charging");
        d.set_full();
        assert!(d.power().unwrap().is_full());
        d.unplug();
        assert_eq!(
            d.power(),
            Some(PowerState {
                level_pct: 100,
                plugged: false,
                charging: false
            })
        );
        d.set_power(None);
        assert_eq!(d.power(), None);
    }

    #[test]
    fn power_survives_a_power_cycle_and_cold_boot_is_counted() {
        let mut d = SimDevice::new();
        d.set_battery(42);
        d.power_cycle();
        assert_eq!(d.power().unwrap().level_pct, 42);
        assert_eq!(d.boot_count(), 0, "power_cycle alone does not boot");
        d.cold_boot();
        assert_eq!(d.boot_count(), 1);
    }

    #[test]
    fn rotate_emits_one_turn_per_detent() {
        let mut d = SimDevice::new();
        for _ in 0..3 {
            assert_eq!(d.rotate_events(EncoderEvent::Cw), [Gesture::Turn(1)]);
        }
        for _ in 0..2 {
            assert_eq!(d.rotate_events(EncoderEvent::Ccw), [Gesture::Turn(-1)]);
        }
    }

    #[test]
    fn detents_in_one_frame_are_one_batched_turn() {
        let mut d = SimDevice::new();
        for _ in 0..3 {
            d.wheel_detent(EncoderEvent::Cw);
        }
        d.wheel_detent(EncoderEvent::Ccw);
        assert!(
            d.take_gesture_log().is_empty(),
            "nothing before the frame ends"
        );
        d.end_frame();
        assert_eq!(d.take_gesture_log(), [Gesture::Turn(2)]);
    }

    #[test]
    fn rotate_reaches_the_editor_only_through_the_recognizer() {
        // Cursor moves only after a non-empty buffer: type, rotate Ccw, insert -> char lands before the end.
        let mut d = SimDevice::new();
        d.tap_key(Key::Digit(1));
        d.tap_key(Key::Digit(2));
        d.rotate(EncoderEvent::Ccw);
        d.tap_key(Key::Digit(3));
        assert!(d.view().buffer.contains('3'));
    }

    #[test]
    fn rotate_leaves_pins_at_the_detent() {
        let mut d = SimDevice::new();
        d.rotate_events(EncoderEvent::Cw);
        assert!(
            d.encoder_pins().a_high() && d.encoder_pins().b_high() && !d.encoder_pins().sw_low()
        );
        d.rotate_events(EncoderEvent::Ccw);
        assert!(d.encoder_pins().a_high() && d.encoder_pins().b_high());
    }

    /// Drag the pins from rest to `state` along valid steps, scanning each.
    fn drag_to(d: &mut SimDevice, state: (bool, bool)) {
        let path: &[(bool, bool)] = match state {
            (false, true) => &[(false, true)],
            (true, false) => &[(true, false)],
            _ => &[(false, true), (false, false)], // 00 reached the CW way
        };
        for &(a, b) in path {
            d.encoder_pins().set(a, b, false);
            assert!(d.scan_events().is_empty());
        }
        d.take_gesture_log();
    }

    #[test]
    fn rotate_after_pins_left_mid_detent_is_exactly_one_event() {
        for state in [(false, true), (false, false), (true, false)] {
            for (ev, want) in [
                (EncoderEvent::Cw, Gesture::Turn(1)),
                (EncoderEvent::Ccw, Gesture::Turn(-1)),
            ] {
                let mut d = SimDevice::new();
                drag_to(&mut d, state);
                assert_eq!(d.rotate_events(ev), [want], "from {state:?}");
            }
        }
    }

    #[test]
    fn rotate_after_a_ccw_half_drag_to_00_is_exactly_one_event() {
        let mut d = SimDevice::new();
        d.encoder_pins().set(true, false, false);
        d.scan_events();
        d.encoder_pins().set(false, false, false);
        d.scan_events();
        assert_eq!(d.rotate_events(EncoderEvent::Cw), [Gesture::Turn(1)]);
        let mut d = SimDevice::new();
        d.encoder_pins().set(true, false, false);
        d.scan_events();
        d.encoder_pins().set(false, false, false);
        d.scan_events();
        assert_eq!(d.rotate_events(EncoderEvent::Ccw), [Gesture::Turn(-1)]);
    }

    #[test]
    fn press_encoder_is_one_click_after_the_window() {
        let mut d = SimDevice::new();
        // The Calculator uses double click: PressStart, PressEnd now, the Click when it closes.
        let g = d.press_encoder_events();
        assert_eq!(
            g.iter().filter(|g| **g == Gesture::Click).count(),
            1,
            "{g:?}"
        );
        assert!(!d.encoder_pins().sw_low());
        assert_eq!(
            d.rotate_events(EncoderEvent::Press).last(),
            Some(&Gesture::Click)
        );
    }

    #[test]
    fn scan_events_feeds_the_recognizer_from_the_pins() {
        let mut d = SimDevice::new();
        for (a, b) in CW_STATES {
            d.encoder_pins().set(a, b, false);
            assert!(d.scan_events().is_empty(), "no key inputs");
        }
        d.end_frame();
        assert_eq!(d.take_gesture_log(), [Gesture::Turn(1)]);
    }

    #[test]
    fn a_held_switch_is_a_long_press_that_opens_the_menu() {
        let mut d = SimDevice::new();
        d.wheel_down();
        for _ in 0..13 {
            d.advance_ms(50);
        }
        assert!(d.shell().menu_open());
        let log = d.take_gesture_log();
        assert!(log.contains(&Gesture::LongPress), "{log:?}");
        d.wheel_up();
        d.advance_ms(50);
        assert!(d.shell().menu_open(), "the release keeps the menu open");
    }

    #[test]
    fn the_recognizer_follows_the_focused_app() {
        let mut d = SimDevice::new();
        assert!(d.shell().uses_double_click());
        d.gesture(Gesture::LongPress);
        d.advance_ms(50);
        assert!(!d.shell().uses_double_click(), "never in the menu");
        // A click in the menu is immediate (no 300 ms window).
        d.wheel_down();
        d.advance_ms(50);
        d.wheel_up();
        d.advance_ms(50);
        assert!(d.take_gesture_log().contains(&Gesture::Click));
    }

    #[test]
    fn device_info_is_the_sims_and_shared() {
        let mut d = SimDevice::new();
        let mut svc = d.store.clone();
        // The default is the shared transcripts' device (calc-host agrees).
        assert_eq!(svc.device_info(), DeviceInfo::default());
        d.set_device_info(DeviceInfo {
            build_hash: "abc1234".into(),
            ..DeviceInfo::default()
        });
        d.power_cycle();
        assert_eq!(svc.device_info().build_hash, "abc1234");
    }

    #[test]
    fn a_held_rim_cancels_a_long_evaluation_then_opens_the_menu() {
        // A4: the rim goes down, then a long evaluation starts; its cancel polls drive the
        // recognizer on simulated time and the long press cancels it.
        let mut d = SimDevice::new();
        d.wheel_down();
        d.advance_ms(10); // the press commits
        // Flat and as long as an entry can be (1024 chars, ~480 steps): one poll at step 256.
        // The poll stands for 700 ms of device time here, so the 600 ms long press falls in it.
        d.set_eval_poll_ms(700);
        let long = alloc::format!("[{}]", "(+ 1 1) ".repeat(120));
        for c in long.chars() {
            d.inject(c);
        }
        d.tap_key(Key::Eq);
        let v = d.view();
        let last = v
            .history
            .last()
            .map(|e| e.output_line())
            .unwrap_or_default();
        let hint = alloc::format!("{:?}", v.hint);
        assert!(
            last.contains("cancel") || hint.contains("cancel"),
            "evaluation cancelled: {last:?} {hint:?}"
        );
        assert!(
            d.shell().menu_open(),
            "the queued LongPress opened the menu"
        );
    }

    #[test]
    fn keys_reach_scan_events_after_debounce() {
        let mut d = SimDevice::new();
        d.matrix().hold(position_of(Key::Digit(7)));
        let mut got = Vec::new();
        for _ in 0..DEBOUNCE_SCANS as usize {
            got.extend(d.scan_events());
        }
        assert_eq!(got, [Input::Key(Key::Digit(7))]);
    }

    #[test]
    fn rotating_while_a_key_is_held_loses_neither() {
        let mut d = SimDevice::new();
        d.matrix().hold(position_of(Key::Eq));
        let mut keys = Vec::new();
        for (a, b) in CW_STATES {
            d.encoder_pins().set(a, b, false);
            for i in d.scan_events() {
                match i {
                    Input::Key(k) => keys.push(k),
                    _ => unreachable!(),
                }
            }
        }
        for _ in 0..DEBOUNCE_SCANS {
            keys.extend(d.scan());
        }
        assert_eq!(keys, [Key::Eq]);
        d.end_frame();
        assert_eq!(d.take_gesture_log(), [Gesture::Turn(1)]);
    }

    #[test]
    fn c_reaches_the_editor_as_down_then_up() {
        let mut d = SimDevice::new();
        d.matrix().hold(position_of(Key::C));
        let mut got = Vec::new();
        for _ in 0..=DEBOUNCE_SCANS {
            got.extend(d.scan_events());
        }
        d.matrix().hold(None);
        for _ in 0..=DEBOUNCE_SCANS {
            got.extend(d.scan_events());
        }
        assert_eq!(got, [Input::KeyDown(Key::C), Input::KeyUp(Key::C)]);
    }

    #[test]
    fn a_short_c_tap_acts_at_release_and_a_hold_turns_off() {
        let mut d = SimDevice::new();
        for k in [Key::Digit(1), Key::Spc, Key::Digit(2)] {
            d.tap_key(k);
        }
        assert_eq!(d.tap_key(Key::C), Some(vec![Key::C]));
        assert_eq!(d.view().buffer, "1 ");
        d.hold_key(Key::C, calc_core::editor::HOLD_OFF_MS - 1);
        assert!(!d.view().off, "released one ms short of the hold");
        assert_eq!(d.view().buffer, "", "a short press is still a C press");
        d.tap_key(Key::Digit(5));
        d.hold_key(Key::C, calc_core::editor::HOLD_OFF_MS);
        assert!(d.view().off);
        assert_eq!(d.view().buffer, "5", "the hold deleted nothing");
        d.tap_key(Key::C);
        assert!(!d.view().off);
        assert_eq!(d.view().buffer, "5", "the waking press only wakes");
    }

    #[test]
    fn tap_key_reports_exactly_that_key() {
        let mut d = SimDevice::new();
        assert_eq!(d.tap_key(Key::Shift), Some(vec![Key::Shift]));
        assert_eq!(d.tap_key(Key::Eq), Some(vec![Key::Eq]));
    }

    #[test]
    fn every_key_has_a_position_and_spares_report_nothing() {
        for k in calc_core::keys::ALL_KEYS {
            assert!(position_of(k).is_some(), "{k:?}");
        }
        let mut d = SimDevice::new();
        for r in 1..ROWS {
            assert!(d.tap_at((r, 5)).is_empty());
        }
    }

    #[test]
    fn shared_services_survive_a_power_cycle_store_and_clock() {
        let mut d = SimDevice::new();
        d.advance_ms(1234);
        d.power_cycle();
        assert_eq!(
            d.now_ms(),
            1234,
            "the clock keeps running across a power cycle"
        );
        let mut s = SharedServices::default();
        let mut t = s.clone();
        s.save_state(&[1, 2, 3]);
        assert_eq!(t.load_state(), Some(vec![1, 2, 3]));
        assert_eq!(t.0.borrow().saves, 1);
    }

    #[test]
    fn power_cycle_resets_the_pins_and_still_takes_keys() {
        let mut d = SimDevice::new();
        d.tap_key(Key::Digit(4));
        d.power_cycle();
        assert_eq!(d.tap_key(Key::Digit(5)), Some(vec![Key::Digit(5)]));
        assert!(d.view().buffer.contains('5'));
    }

    #[test]
    fn power_cycle_restores_ans_m_and_history() {
        let mut d = SimDevice::new();
        for c in "(+ 40 2)".chars() {
            d.inject(c);
        }
        d.tap_key(Key::Eq);
        // Saving is idle-based (SAVE_IDLE_MS after the first change), not per evaluation.
        d.advance_ms(2000);
        assert!(d.save_count() >= 1, "an evaluation saves once idle");
        assert!(d.saved_bytes().is_some());
        let before = d.view().history.len();
        d.power_cycle();
        assert_eq!(d.view().history.len(), before);
        assert_eq!(d.view().ans.as_deref(), Some("42"));
    }

    #[test]
    fn a_nearly_dead_battery_asks_for_frames_until_off() {
        let mut d = SimDevice::new();
        for (level_pct, plugged, want) in [(4, false, false), (3, false, true), (3, true, false)] {
            d.set_power(Some(PowerState {
                level_pct,
                plugged,
                charging: plugged,
            }));
            for _ in 0..20 {
                d.advance_ms(100); // the plugged fact is debounced
            }
            assert_eq!(d.animating(), want, "{level_pct} {plugged}");
        }
        d.set_power(Some(PowerState {
            level_pct: 3,
            plugged: false,
            charging: false,
        }));
        d.set_auto_off_ms(1000);
        d.advance_ms(2000);
        assert!(d.view().off && !d.animating());
    }

    #[test]
    fn advance_ms_reaches_auto_off() {
        let mut d = SimDevice::new();
        d.set_auto_off_ms(1000);
        d.advance_ms(999);
        assert!(!d.view().off);
        d.advance_ms(2);
        assert!(d.view().off);
        // Any key wakes it into the previous state.
        d.tap_key(Key::Digit(1));
        assert!(!d.view().off);
    }

    #[test]
    fn gpio_lookup_uses_the_pin_table() {
        let p = SimEncoderPins::default();
        assert_eq!(p.gpio_is_high(pins::ENC_A), Some(true));
        p.set(false, true, true);
        assert_eq!(p.gpio_is_high(pins::ENC_A), Some(false));
        assert_eq!(p.gpio_is_high(pins::ENC_SW), Some(false));
        assert_eq!(p.gpio_is_high(pins::UART_TX), None);
    }
}
