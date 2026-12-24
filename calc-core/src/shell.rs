//! The shell: app registry, menu state machine, frame clock. Contract: docs/CONTRACTS.md §15.2, §15.9.
//!
//! The shell owns the apps and routes gestures and keys (§15.1, §15.2). Logical state changes at
//! once (a click launches the focused app in that call); the animations (`motion`) and the dither
//! `Transition` are cosmetic frames on top, advanced by `tick` at `FRAME_MS`. That keeps the state
//! machine testable and transcripts deterministic without a clock.
//!
//! OFF and auto-off belong to the shell (§15.9 rule 1): the Calculator gets C events unchanged
//! while it is in front; elsewhere the shell times a held C itself. The shell ticks the Calculator
//! every `tick` and reports activity in other apps to it. While off, `view()` is the Calculator's
//! off view (blank) and the first key or wheel press wakes the device and is consumed.
//!
//! A4 (a long press during an evaluation cancels it) is the driver's job (§15.9 rule 2): the target
//! raises the cancel flag on the Editor's `Services` when the recognizer fires `LongPress`, then
//! queues the gesture for `Shell::gesture`. Nothing here implements it.
use crate::app::AppSound;
use crate::app::{App, AppId, EvalAnswer, EvalRequest};
use crate::calculator::Calculator;
use crate::editor::{Editor, HOLD_OFF_MS};
use crate::eval_service::Evaluator;
use crate::keys::{EncoderEvent, Input, Key};
use crate::motion::{self, FocusGlide, NeedleDrop, Spring};
use crate::services::{PowerState, SaveError, Services, StoreWrite};
use crate::transcript::Step;
use crate::view::{
    AppView, BatteryStep, BatteryView, FX_ONE, Fx, LineStyle, ListMotion, MenuView, NoticeText,
    PREF_AUTO_OFF_MS, PREF_MENU_LINE_STYLE, PREF_MUTE_HINT, PREF_SOUND, PREF_TEXT_SIZE, PREF_THEME,
    PowerAnim, PowerAnimKind, ShellView, SoundToast, StatusView, TextSize, TransitionKind,
};
use crate::wheel::{FRAME_MS, Gesture, MENU_IDLE_MS, Side, Wheel};
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

/// Frames of the open / launch / return dither (A10).
pub const TRANSITION_FRAMES: u8 = 4;
/// One menu row, `Fx` (§15.9 rule 13: `motion::ROW_PITCH_PX`).
pub const ROW_GAP_FX: Fx = motion::ROW_PITCH_PX * FX_ONE;
/// Needle-drop peak, `Fx`: `calc_device::screen::NEEDLE_REACH_PX` (2 px), the peak the renderer
/// expects (calc-device has a test that the two agree).
pub const NEEDLE_REACH_FX: Fx = 2 * FX_ONE;

/// A sound the shell asks the host to play (CONTRACTS §19.12, S-210). The shell queues cues; each
/// host drains them with `Shell::take_sound_cues` and maps `Click` to `SystemSound::Click` and
/// `Tone(k)` to `SystemSound::Tone(i)`, `i` the index of `k` in `ALL_KEYS`. calc-core does not
/// depend on `calc-audio`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundCue {
    Click,
    Tone(Key),
}

/// The key-sound preference: 0 Off (default, also when missing), 1 Click, 2 Tone.
pub const PREF_KEY_SOUND: &str = "key_sound";

/// How long the note after SHIFT+0 stays, and the one that teaches it.
pub const SOUND_TOAST_MS: u64 = 1000;
pub const HINT_TOAST_MS: u64 = 3000;

/// Every pin and bus back to rest (CADR-0137): at boot, when the front app ends, fails or leaves the
/// front, and before sleep.
fn reset_io(svc: &mut dyn Services) {
    let _ = svc.io(crate::services::IoOp::Reset, &mut []);
}

/// The requests taken from an app in one go.
const MAX_ASKS: usize = 16;

/// A notice of a refused save stays this long, and comes once in this time for one app.
pub const SAVE_NOTICE_MS: u64 = 2000;
pub const SAVE_NOTICE_EVERY_MS: u64 = 60_000;
/// The most cues the shell keeps between two drains; beyond it the oldest cue is dropped.
pub const SOUND_CUE_CAP: usize = 16;

/// Apps are registered as factories so an evicted app can be launched again (§15.9 rule 11).
pub type AppFactory = fn() -> Box<dyn App>;

/// What a Calculator that loads needs: 90 KB in use, and what its next call and an evaluation take.
const CALCULATOR_NEEDS: usize = 130 * 1024;

/// Why `Shell::register` refused an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegisterError {
    /// A non-system app claimed a name in the reserved `system/` namespace.
    ReservedName,
    /// An app with this id is already registered.
    Duplicate,
}

/// Why `Shell::new` refused its arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewError {
    /// The first app is not `system/calculator`.
    NotCalculator,
    /// A system factory made an app outside the reserved `system/` namespace, or another Calculator.
    BadSystemApp,
    /// Two apps share an id.
    Duplicate,
}

struct Entry {
    id: AppId,
    name: String,
    /// `None` for the Calculator (always resident, built by the caller).
    make: Option<AppFactory>,
    /// `None` while the app is not resident.
    app: Option<Box<dyn App>>,
}

struct MenuState {
    focus: usize,
    last_activity_ms: u64,
    spring: Spring,
    glide: FocusGlide,
    needle: NeedleDrop,
    line_style: LineStyle,
    /// The wheel that opened the menu (CADR-0106).
    side: Side,
}

struct Trans {
    kind: TransitionKind,
    frame: u8,
    /// The transition leaves this app (not the menu): C at an app's root.
    from_app: Option<usize>,
    /// A Launch holds at frame 0 until the needle has landed.
    landed: bool,
}

impl Trans {
    fn new(kind: TransitionKind) -> Trans {
        Trans {
            kind,
            frame: 0,
            from_app: None,
            landed: kind != TransitionKind::Launch,
        }
    }
}

/// Whether a wheel's latest press began while the other rim was active (decision 13).
#[derive(Clone, Copy, PartialEq, Eq)]
enum OtherPress {
    No,
    Held,
    /// Let go; its click may still be waiting.
    Released,
}

/// Owns the apps (menu order: Calculator, installed apps, Preferences, About) and the current one.
pub struct Shell {
    apps: Vec<Entry>,
    /// The foreground app; while the menu is open, the app it came from.
    current: usize,
    open: bool,
    menu: MenuState,
    /// The one non-Calculator app kept resident (A5).
    resident_other: Option<usize>,
    transition: Option<Trans>,
    next_frame_ms: Option<u64>,
    /// Frames the rim has been in (0 = not pressed); drives the press sink.
    press_frames: u8,
    hold_charge: Option<u8>,
    /// A `LongPress` of this wheel closed the menu or woke the device: drop its `Turn`s until its
    /// next `PressEnd` (§15.9 rule 5). Indexed by `Side::index`.
    drop_until_press_end: [bool; 2],
    /// The same press: drop its `LongPressRelease`, which comes just after the `PressEnd`.
    drop_release: [bool; 2],
    /// The rim that was pressed first, until it is let go (CADR-0106 decision 13).
    active_rim: Option<Side>,
    /// Presses that began while the other rim was active. Indexed by `Side::index`.
    other_press: [OtherPress; 2],
    /// The layout of Preferences: the side of the menu that last launched an app.
    launch_side: Side,
    /// C went down at this time: after `HOLD_OFF_MS` the shell turns the device off.
    c_down_ms: Option<u64>,
    /// The next `KeyUp(C)` belongs to a C press the shell already used up.
    c_swallow_up: bool,
    /// The device is off (hold C, auto-off).
    off: bool,
    /// The time of the last input of any kind, `None` before the first tick or input.
    last_input_ms: Option<u64>,
    /// Off after this long without input; 0 is never.
    auto_off_ms: u64,
    /// The cold-boot animation while it runs (§16.3).
    boot: Option<BootState>,
    /// The picture the next `boot` shows (`set_boot_art`).
    boot_art: u8,
    /// Power polling, event detection and the running power animation (§16.4).
    power: PowerWatch,
    /// The last `now_ms` the shell saw (drives the 1 Hz blink in `status()`).
    last_now_ms: u64,
    text_size: TextSize,
    /// The dark theme (`PREF_THEME`).
    dark: bool,
    /// Sound cues not yet drained by the host, oldest first, at most `SOUND_CUE_CAP` (§19.12).
    /// Nothing queues a cue yet (SND1-T11 does).
    sound_cues: Vec<SoundCue>,
    /// The app whose sound the host was last given (`take_app_sound`).
    sound_owner: Option<AppId>,
    /// SHIFT is down, and no other key than 0 was pressed since (ASK-0104).
    shift_held: bool,
    /// The next `KeyUp` of 0 belongs to a press that muted.
    mute_up: bool,
    /// The note about the sound, and when it goes.
    sound_toast: Option<(SoundToast, u64)>,
    /// The host wants the "SHIFT 0 mutes" note (`set_mute_hint`).
    mute_hint: bool,
    /// The Calculator failed and was loaded again since it last came to the front (§20.5).
    calc_reloaded: bool,
    /// The pins were reset since the front app failed (CADR-0137).
    io_reset_failed: bool,
    /// The link to another calculator a host gave (CADR-0182): the front app has it while awake.
    link: Option<crate::link::Link>,
    /// The person's evaluator, for apps with `:eval` (§20.2).
    person: Option<Person>,
    /// The front app's evaluations that wait, oldest first: id, source, bind.
    evals: Vec<(i64, String, bool)>,
    /// Refused saves and what was said about them (CADR-0058 decision 3).
    refusals: Vec<Refusal>,
    /// The notice on the screen, and when it goes.
    notice: Option<(NoticeText, u64)>,
}

/// The person's evaluator, and whether its session changed since it was saved. Shared with the
/// `WithSession` of a call.
#[derive(Clone)]
struct Person {
    eval: Rc<RefCell<Evaluator>>,
    dirty: Rc<Cell<bool>>,
}

/// The key of the person's session, beside the Calculator's own (§20.1), and its most bytes.
pub const SESSION_KEY: &str = "session";
pub const SESSION_MAX: usize = 20 * 1024;
/// What is kept when the heap has no room for `SESSION_MAX`: the answers, and few definitions.
const SESSION_SHORT: usize = 2 * 1024;

/// `svc`, with the person's session added to every save of the Calculator, so a cut never keeps one
/// without the other (§20.1).
struct WithSession<'a> {
    svc: &'a mut dyn Services,
    person: Option<Person>,
}

impl Services for WithSession<'_> {
    fn load_state(&mut self) -> Option<Vec<u8>> {
        self.svc.load_state()
    }
    fn save_state(&mut self, bytes: &[u8]) {
        self.svc.save_state(bytes);
    }
    fn now_ms(&mut self) -> u64 {
        self.svc.now_ms()
    }
    fn cancel_requested(&mut self) -> bool {
        self.svc.cancel_requested()
    }
    fn busy(&mut self) {
        self.svc.busy();
    }
    fn device_info(&mut self) -> crate::services::DeviceInfo {
        self.svc.device_info()
    }
    fn pref_get(&mut self, key: &str) -> Option<u32> {
        self.svc.pref_get(key)
    }
    fn pref_set(&mut self, key: &str, value: u32) {
        self.svc.pref_set(key, value);
    }
    fn power(&mut self) -> Option<PowerState> {
        self.svc.power()
    }
    fn store_get(&mut self, app: &str, key: &str) -> Option<Vec<u8>> {
        self.svc.store_get(app, key)
    }
    fn io(
        &mut self,
        op: crate::services::IoOp<'_>,
        out: &mut [u8],
    ) -> Result<usize, crate::services::IoError> {
        self.svc.io(op, out)
    }
    // The host's capabilities reach every app through here, not the Calculator alone: without these,
    // an app's `[:file/read ...]` met the trait default (`Unsupported`) in the simulator window.
    fn host(
        &mut self,
        op: crate::services::HostOp<'_>,
    ) -> Result<crate::services::HostDone, crate::services::HostError> {
        self.svc.host(op)
    }
    fn host_poll(&mut self, app: &str) -> Option<crate::services::HostEvent> {
        self.svc.host_poll(app)
    }
    fn today(&mut self) -> Option<crate::services::Date> {
        self.svc.today()
    }
    fn store_commit(
        &mut self,
        app: &str,
        writes: &mut dyn Iterator<Item = Result<StoreWrite, SaveError>>,
    ) -> Result<(), SaveError> {
        let Some(p) = self
            .person
            .as_ref()
            .filter(|p| app == AppId::CALCULATOR.as_str() && p.dirty.get())
        else {
            return self.svc.store_commit(app, writes);
        };
        // Made when the store asks for it, so the heap holds one value at a time. Without room for it the
        // Calculator's own writes still go, and the session waits.
        let made = Cell::new(false);
        let session = core::iter::once_with(|| {
            let e = p.eval.try_borrow().ok()?;
            let bytes = e
                .save_session(SESSION_MAX)
                .or_else(|_| e.save_session(SESSION_SHORT))
                .ok()?;
            made.set(true);
            Some(Ok(StoreWrite {
                key: SESSION_KEY.to_string(),
                value: Some(bytes),
            }))
        });
        self.svc
            .store_commit(app, &mut writes.chain(session.flatten()))?;
        if made.get() {
            p.dirty.set(false);
        }
        Ok(())
    }
}

/// The refused saves of one app.
struct Refusal {
    id: AppId,
    name: String,
    /// When its last notice was shown.
    shown_ms: Option<u64>,
    /// Refusals nobody was told about yet.
    waiting: u16,
    /// Writes were dropped: the app's state went.
    lost: bool,
}

struct BootState {
    frame: u8,
    name: String,
    art: u8,
}

/// What the shell remembers of the power source between ticks.
#[derive(Default)]
struct PowerWatch {
    /// The last polled state (`None`: the target has no power information).
    state: Option<PowerState>,
    /// The confirmed `plugged` fact; `None` until the first poll sets the baseline.
    plugged: Option<bool>,
    /// The confirmed `is_full` fact (meaningful once `plugged` is `Some`).
    full: bool,
    /// When a different `plugged` was first seen; fires after `POWER_DEBOUNCE_MS` of staying.
    plug_since: Option<u64>,
    full_since: Option<u64>,
    /// Full has played in this plug session; only a confirmed unplug re-arms it.
    full_played: bool,
    /// The running animation and its frame.
    anim: Option<(PowerAnimKind, u8)>,
}

impl PowerWatch {
    /// The next poll sets a new baseline (no event for what changed meanwhile).
    fn rebaseline(&mut self) {
        self.plugged = None;
        self.plug_since = None;
        self.full_since = None;
        self.anim = None;
    }

    fn forget(&mut self) {
        *self = PowerWatch::default();
    }
}

fn power_anim_frames(kind: PowerAnimKind) -> u8 {
    match kind {
        PowerAnimKind::PlugIn => motion::PLUG_FRAMES,
        PowerAnimKind::Unplug => motion::UNPLUG_FRAMES,
        PowerAnimKind::Full => motion::FULL_FRAMES,
    }
}

fn rank(id: AppId) -> u8 {
    match id {
        AppId::CALCULATOR => 0,
        AppId::PREFERENCES => 2,
        AppId::ABOUT => 3,
        _ if id.is_reserved() => 2,
        _ => 1,
    }
}

impl Shell {
    /// A shell around `calculator` (its id must be `system/calculator`) plus the system apps made
    /// by `system` (Preferences, About: ids in the `system/` namespace). The order is fixed here:
    /// Calculator first, then the system apps by rank (Preferences, About last).
    pub fn new(calculator: Box<dyn App>, system: Vec<AppFactory>) -> Result<Shell, NewError> {
        if calculator.id() != AppId::CALCULATOR {
            return Err(NewError::NotCalculator);
        }
        // The idle clock starts when the editor was made; without one, at the first tick.
        let made_at = calculator.editor().map(Editor::last_input_ms);
        let mut apps = alloc::vec![Entry {
            id: AppId::CALCULATOR,
            name: calculator.name().to_string(),
            make: None,
            app: Some(calculator),
        }];
        let mut sys: Vec<Entry> = Vec::new();
        for make in system {
            let a = make();
            let id = a.id();
            if !id.is_reserved() || id == AppId::CALCULATOR {
                return Err(NewError::BadSystemApp);
            }
            if sys.iter().any(|e| e.id == id) {
                return Err(NewError::Duplicate);
            }
            sys.push(Entry {
                id,
                name: a.name().to_string(),
                make: Some(make),
                app: None,
            });
        }
        sys.sort_by_key(|e| rank(e.id)); // stable
        apps.extend(sys);
        Ok(Shell {
            apps,
            current: 0,
            open: false,
            menu: MenuState {
                focus: 0,
                last_activity_ms: 0,
                spring: Spring::new(),
                glide: FocusGlide::default(),
                needle: NeedleDrop::default(),
                line_style: LineStyle::default(),
                side: Side::Right,
            },
            resident_other: None,
            transition: None,
            next_frame_ms: None,
            press_frames: 0,
            hold_charge: None,
            drop_until_press_end: [false; 2],
            drop_release: [false; 2],
            active_rim: None,
            other_press: [OtherPress::No; 2],
            launch_side: Side::Right,
            c_down_ms: None,
            c_swallow_up: false,
            off: false,
            last_input_ms: made_at,
            auto_off_ms: crate::editor::AUTO_OFF_MS,
            boot: None,
            boot_art: 0,
            power: PowerWatch::default(),
            last_now_ms: 0,
            text_size: TextSize::default(),
            dark: false,
            sound_cues: Vec::new(),
            sound_owner: None,
            shift_held: false,
            mute_up: false,
            sound_toast: None,
            mute_hint: false,
            calc_reloaded: false,
            io_reset_failed: false,
            link: None,
            person: None,
            evals: Vec::new(),
            refusals: Vec::new(),
            notice: None,
        })
    }

    /// Drain the queued sound cues, oldest first (CONTRACTS §19.12). Hosts call it once per frame.
    pub fn take_sound_cues(&mut self) -> Vec<SoundCue> {
        core::mem::take(&mut self.sound_cues)
    }

    /// The newest sound the front app asked for, or `Stop` once when the app that last played is
    /// no longer in front (the menu opened, another app took its place, the device is off):
    /// leaving an app silences it (`docs/design/sound-system.md` §6). A host that can play says so
    /// with `clojure_app::set_sound(true)` and calls this once per frame.
    pub fn take_app_sound(&mut self) -> Option<AppSound> {
        let id = self.apps[self.current].id;
        let front = !self.open && !self.is_off();
        if let Some(owner) = self.sound_owner
            && !(front && owner == id)
        {
            self.sound_owner = None;
            return Some(AppSound::Stop);
        }
        let asked = self.app_mut(self.current).take_sound();
        if !front {
            // An app behind the menu keeps no sound for later.
            while self.app_mut(self.current).take_sound().is_some() {}
            return None;
        }
        match &asked {
            Some(AppSound::Stop) => self.sound_owner = None,
            Some(_) => self.sound_owner = Some(id),
            None => {}
        }
        asked
    }

    /// Start the cold-boot animation (§16.3): `ShellView::Boot` for `motion::BOOT_FRAMES` frames
    /// (driven by `tick`), then the Calculator. The model name is `svc.device_info().model`
    /// (`MODEL_NAME` when empty).
    ///
    /// Targets call this once on a COLD start only: the sim page load and its Power cycle
    /// (`SimDevice::power_cycle`), a device reset (calc-fw-rp2350 / calc-qemu at startup), and the
    /// transcript token `BOOT`. NOT on wake from OFF (wake stays instant, which the shell does by
    /// itself). Does nothing while the device is off. The first key or wheel gesture ends the
    /// animation and is delivered. The power baseline restarts: the first poll afterwards sets it.
    /// The saved auto-off time is applied here too, even when the animation does not run.
    pub fn boot(&mut self, svc: &mut dyn Services) {
        let svc = &mut self.with_session(svc);
        reset_io(svc);
        self.apply_auto_off(svc);
        self.apply_text_size(svc);
        self.apply_theme(svc);
        if self.is_off() {
            return;
        }
        let mut name = svc.device_info().model;
        if name.is_empty() {
            name = crate::services::MODEL_NAME.to_string();
        }
        // A cold start: the Calculator in front, the menu closed, nothing half-played.
        let calc_suspended = self.open || self.current != 0;
        if !self.open && self.current != 0 {
            self.suspend(self.current, svc);
        }
        self.open = false;
        if calc_suspended {
            self.enter(0, svc); // resumes the Calculator
        }
        self.transition = None;
        self.menu.spring = Spring::new();
        self.menu.glide = FocusGlide::default();
        self.menu.needle = NeedleDrop::default();
        self.press_frames = 0;
        self.hold_charge = None;
        self.drop_until_press_end = [false; 2];
        self.drop_release = [false; 2];
        self.active_rim = None;
        self.other_press = [OtherPress::No; 2];
        self.c_down_ms = None;
        self.c_swallow_up = false;
        self.boot = Some(BootState {
            frame: 0,
            name,
            art: self.boot_art,
        });
        self.next_frame_ms = None;
        self.power.forget();
    }

    /// Choose the picture of the next `boot` from a raw random byte (CADR-0108). Only a target calls
    /// it, just before `boot`, so transcripts and goldens, which never do, always show picture 0.
    pub fn set_boot_art(&mut self, pick: u8) {
        self.boot_art = pick % motion::BOOT_ART_COUNT;
    }

    /// Whether the boot animation is running.
    pub fn booting(&self) -> bool {
        self.boot.is_some()
    }

    /// The standard device shell around `editor`: Calculator, Preferences, About.
    pub fn standard(editor: Editor) -> Shell {
        Self::with_calculator(Box::new(Calculator::new(editor)))
    }

    /// The same with another Calculator (CLC1-T8).
    pub fn with_calculator(calculator: Box<dyn App>) -> Shell {
        fn prefs() -> Box<dyn App> {
            Box::new(crate::prefs::Prefs::new())
        }
        fn about() -> Box<dyn App> {
            Box::new(crate::about::About::new())
        }
        #[allow(clippy::expect_used, reason = "audited: the two standard apps are fixed and valid; a test builds this")]
        let shell = Shell::new(calculator, alloc::vec![prefs as AppFactory, about])
            .expect("the standard apps are valid");
        shell
    }

    /// Register an installed (non-system) app. It lands after Calculator and any installed apps
    /// before it, and before Preferences. The factory is called once now to read the id and name,
    /// and again each time the app is launched after being evicted.
    pub fn register(&mut self, make: AppFactory) -> Result<(), RegisterError> {
        let probe = make();
        let id = probe.id();
        if id.is_reserved() {
            return Err(RegisterError::ReservedName);
        }
        if self.apps.iter().any(|a| a.id == id) {
            return Err(RegisterError::Duplicate);
        }
        let pos = self
            .apps
            .iter()
            .position(|a| rank(a.id) >= 2)
            .unwrap_or(self.apps.len());
        self.apps.insert(
            pos,
            Entry {
                id,
                name: probe.name().to_string(),
                make: Some(make),
                app: None,
            },
        );
        let shift = |i: &mut usize| {
            if *i >= pos {
                *i += 1;
            }
        };
        shift(&mut self.current);
        shift(&mut self.menu.focus);
        if let Some(r) = self.resident_other.as_mut() {
            shift(r);
        }
        Ok(())
    }

    /// Remove an installed app (a host replaces or drops source it installed). Its state is
    /// dropped with no `on_suspend`, as when an app is evicted. If it was in front, or the menu
    /// came from it, the Calculator takes its place; a running transition ends (it holds app
    /// indices). Returns false
    /// for an id that is not an installed app (the system apps cannot be removed).
    pub fn unregister(&mut self, id: AppId, svc: &mut dyn Services) -> bool {
        let svc = &mut self.with_session(svc);
        if id.is_reserved() {
            return false;
        }
        let Some(pos) = self.apps.iter().position(|a| a.id == id) else {
            return false;
        };
        self.evict(pos, svc);
        self.apps.remove(pos);
        let was_current = self.current == pos;
        let fix = |i: &mut usize| {
            if *i > pos {
                *i -= 1;
            }
        };
        if was_current {
            self.current = 0;
        } else {
            fix(&mut self.current);
        }
        fix(&mut self.menu.focus);
        self.menu.focus = self.menu.focus.min(self.apps.len() - 1);
        self.resident_other = match self.resident_other {
            Some(r) if r == pos => None,
            Some(r) if r > pos => Some(r - 1),
            other => other,
        };
        // A transition holds app indices (`from_app`), which just moved: end it.
        self.transition = None;
        if was_current {
            self.evals.clear();
        }
        if was_current && !self.open {
            self.enter(0, svc);
        } else if was_current {
            self.load_calculator();
        }
        true
    }

    /// End the resident non-Calculator app, as eviction does (its state is dropped with no
    /// `on_suspend`). If it was in front, the Calculator takes its place. An installer calls this
    /// first, so a new app is checked with the memory the device has free when only the
    /// Calculator runs.
    pub fn evict_resident(&mut self, svc: &mut dyn Services) {
        let svc = &mut self.with_session(svc);
        if let Some(r) = self.resident_other.take() {
            if r == self.current {
                self.evals.clear();
            }
            self.evict(r, svc);
        }
        if self.current != 0 {
            self.current = 0;
            self.transition = None;
            if self.open {
                self.load_calculator();
            } else {
                self.enter(0, svc);
            }
        }
    }

    /// Load the Calculator behind an open menu, whose "back" it now is.
    fn load_calculator(&mut self) {
        let e = &mut self.apps[0];
        if let (None, Some(make)) = (&e.app, e.make) {
            e.app = Some(make());
        }
    }

    #[allow(clippy::expect_used, reason = "audited: the shell keeps its Calculator first and one app resident")]
    fn app(&self, i: usize) -> &dyn App {
        self.apps[i]
            .app
            .as_deref()
            .expect("a foreground or calculator app is resident")
    }

    #[allow(clippy::expect_used, reason = "audited: the shell keeps its Calculator first and one app resident")]
    fn app_mut(&mut self, i: usize) -> &mut dyn App {
        self.apps[i]
            .app
            .as_deref_mut()
            .expect("a foreground or calculator app is resident")
    }

    /// The Calculator's editor (hosts flush it; `SimDevice` reads it).
    #[allow(clippy::expect_used, reason = "audited: the shell keeps its Calculator first and one app resident")]
    pub fn editor(&self) -> &Editor {
        self.app(0).editor().expect("the Calculator is first")
    }

    #[allow(clippy::expect_used, reason = "audited: the shell keeps its Calculator first and one app resident")]
    pub fn editor_mut(&mut self) -> &mut Editor {
        self.app_mut(0)
            .editor_mut()
            .expect("the Calculator is first")
    }

    /// The device is off (hold C, or auto-off).
    pub fn is_off(&self) -> bool {
        self.off
    }

    /// Off, as a held C does: the resident apps save and the screen is blank. Any input wakes it
    /// exactly where it was.
    pub fn power_off(&mut self, svc: &mut dyn Services) {
        let svc = &mut self.with_session(svc);
        self.power_off_inner(svc);
    }

    fn power_off_inner(&mut self, svc: &mut dyn Services) {
        if self.off {
            return;
        }
        self.off = true;
        self.c_down_ms = None;
        self.shift_held = false;
        self.mute_up = false;
        for e in &mut self.apps {
            if let Some(a) = e.app.as_deref_mut() {
                a.on_sleep(svc);
            }
        }
        if let Some(a) = self.apps[self.current].app.as_deref_mut() {
            a.set_link(None);
        }
        reset_io(svc);
        self.save_session(svc);
    }

    /// Save whatever the resident apps have not saved yet: a host calls it before it sleeps or ends.
    pub fn flush(&mut self, svc: &mut dyn Services) {
        let svc = &mut self.with_session(svc);
        for e in &mut self.apps {
            if let Some(a) = e.app.as_deref_mut() {
                a.flush(svc);
            }
        }
        self.save_session(svc);
    }

    /// `svc` for one call of the shell, with the session in the Calculator's saves.
    fn with_session<'a>(&self, svc: &'a mut dyn Services) -> WithSession<'a> {
        WithSession {
            svc,
            person: self.person.clone(),
        }
    }

    /// What the Calculator shows, whichever kind it is (the serial console's lines: the typed line and
    /// the newest entry). `None` while it is unloaded.
    pub fn calculator_view(&self) -> Option<crate::editor::View<'_>> {
        match self.apps[0].app.as_deref()?.view() {
            AppView::Calculator(v) => Some(v),
            _ => None,
        }
    }

    fn wake(&mut self, svc: &mut dyn Services) {
        self.off = false;
        self.note_activity(svc);
        for e in &mut self.apps {
            if let Some(a) = e.app.as_deref_mut() {
                a.on_wake(svc);
            }
        }
        self.give_link();
        self.power.rebaseline();
    }

    /// A host's link to another calculator (CADR-0182), or `None` when it has none. The app in front
    /// has it while the device is awake and the menu is closed.
    pub fn set_link(&mut self, link: Option<crate::link::Link>) {
        if let Some(a) = self.apps[self.current].app.as_deref_mut() {
            a.set_link(None);
        }
        self.link = link;
        self.give_link();
    }

    fn give_link(&mut self) {
        if self.link.is_none() || self.off || self.open {
            return;
        }
        let link = self.link.clone();
        if let Some(a) = self.apps[self.current].app.as_deref_mut() {
            a.set_link(link);
        }
    }

    /// Restart the idle clock (§15.9 rule 1).
    fn note_activity(&mut self, svc: &mut dyn Services) {
        self.last_input_ms = Some(svc.now_ms());
    }

    /// The idle time before the device goes off; 0 is never.
    pub fn auto_off_ms(&self) -> u64 {
        self.auto_off_ms
    }

    pub fn set_auto_off_ms(&mut self, ms: u64) {
        self.auto_off_ms = ms;
    }

    /// Let the Calculator be unloaded when another app comes to the front, and made again by `make`
    /// when it is (CADR-0117 decision 4). Without it (the Rust one) it stays loaded.
    pub fn set_calculator_factory(&mut self, make: AppFactory) {
        self.apps[0].make = Some(make);
    }

    /// The Calculator comes to the front at power on: a Clojure one loads now.
    pub fn start_calculator(&mut self, svc: &mut dyn Services) {
        self.note_activity(svc);
        let svc = &mut self.with_session(svc);
        self.give_vars(0);
        self.app_mut(0).on_resume(svc);
        self.give_link();
    }

    /// Run a short C of the Calculator, when C went down there and is used up now.
    fn c_chord(&mut self, svc: &mut dyn Services) {
        if self.c_down_ms.take().is_some() {
            self.c_swallow_up = true;
            self.app_mut(0).on_key(Input::Key(Key::C), svc);
        }
    }

    /// A C that is down does nothing more: the menu opened, or another app came to the front.
    fn cancel_c(&mut self) {
        if self.c_down_ms.take().is_some() {
            self.c_swallow_up = true;
        }
    }

    fn on_calculator(&self) -> bool {
        self.current == 0
    }

    /// Hand a transcript step to the shell. `Wait` needs the caller's clock and is ignored here.
    pub fn step(&mut self, step: Step, svc: &mut dyn Services) {
        match step {
            Step::Input(i) => self.input(i, svc),
            Step::Gesture(g, side) => self.gesture(g, side, svc),
            Step::Boot => self.boot(svc),
            // `Wait` needs the caller's clock; the power steps change the host's power source
            // (`Step::power_after`), which the next `tick` polls.
            Step::Wait(_) | Step::Plug | Step::Unplug | Step::Battery(_) | Step::Full => {}
        }
    }

    /// One gesture of one wheel (§15.1 routing table; two wheels: CADR-0106 decision 13).
    pub fn gesture(&mut self, g: Gesture, side: Side, svc: &mut dyn Services) {
        let svc = &mut self.with_session(svc);
        self.gesture_inner(g, side, svc);
        self.pump(svc);
    }

    fn gesture_inner(&mut self, g: Gesture, side: Side, svc: &mut dyn Services) {
        self.boot = None; // the first gesture ends the boot and is delivered below (§16.3)
        if g == Gesture::PressStart || matches!(g, Gesture::Turn(_) | Gesture::Click) {
            self.shift_held = false; // a SHIFT whose release never came (key notation) ends here
        }
        // Every press and release is followed, also while off, so a rim is never left active and
        // nothing of an earlier press is left dropped.
        let other_rim = self.follow_rims(g, side);
        match g {
            Gesture::PressStart => {
                self.drop_until_press_end[side.index()] = false;
                self.drop_release[side.index()] = false;
            }
            Gesture::PressEnd => self.drop_until_press_end[side.index()] = false,
            _ => {}
        }
        let signal = matches!(
            g,
            Gesture::PressStart | Gesture::PressCancel | Gesture::PressEnd | Gesture::HoldCharge(_)
        );
        if self.open {
            self.menu.last_activity_ms = svc.now_ms();
        }
        if self.is_off() {
            // Off: the first wheel press wakes into exactly where you were, and is consumed.
            if !signal && !matches!(g, Gesture::LongPressRelease { .. }) {
                self.wake(svc);
                // A long press that wakes the device owns the held rim: drop its turns and release.
                if g == Gesture::LongPress && !other_rim {
                    self.drop_until_press_end[side.index()] = true;
                    self.drop_release[side.index()] = true;
                }
            }
            return;
        }
        if !signal {
            self.note_activity(svc);
        }
        // The other rim, while one is active: no animation and no long press; in the menu no click.
        if other_rim
            && (signal
                || matches!(g, Gesture::LongPress | Gesture::LongPressRelease { .. })
                || (self.open && matches!(g, Gesture::Click | Gesture::DoubleClick)))
        {
            return;
        }
        match g {
            Gesture::PressStart => self.press_frames = 1,
            Gesture::PressCancel => {
                self.press_frames = 0;
                self.hold_charge = None;
            }
            Gesture::PressEnd => self.rim_released(),
            Gesture::HoldCharge(f) => self.hold_charge = Some(f),
            Gesture::LongPress => {
                self.rim_released();
                self.drop_until_press_end[side.index()] = self.open;
                self.drop_release[side.index()] = self.open;
                if self.open {
                    self.leave_menu(self.current, TransitionKind::Return, svc);
                } else {
                    self.open_menu(side, svc);
                }
            }
            Gesture::LongPressRelease { turned } => {
                if core::mem::take(&mut self.drop_release[side.index()]) {
                    return;
                }
                self.rim_released();
                if self.open && turned != 0 {
                    self.leave_menu(self.menu.focus, TransitionKind::Launch, svc);
                }
            }
            Gesture::Turn(n) => {
                if n == 0 || self.drop_until_press_end[side.index()] {
                } else if self.open {
                    self.menu_turn(n);
                } else if self.app(self.current).wheel_use().turn {
                    if self.on_calculator() {
                        self.c_chord(svc);
                    }
                    self.app_mut(self.current)
                        .on_wheel(Wheel::Turn(n), side, svc);
                }
            }
            Gesture::Click => {
                self.click_released(side);
                if self.open {
                    self.leave_menu(self.menu.focus, TransitionKind::Launch, svc);
                } else if self.app(self.current).wheel_use().click {
                    let in_options = !self.app(self.current).at_root();
                    self.app_mut(self.current).on_wheel(Wheel::Click, side, svc);
                    if self.current_id() == AppId::PREFERENCES {
                        self.apply_auto_off(svc);
                        // A host's `set_text_size` holds until the player keeps a size.
                        let kept = in_options
                            && matches!(self.app(self.current).view(),
                                crate::view::AppView::Prefs(v) if v.level == crate::view::PrefsLevel::Settings
                                    && v.focus == crate::prefs::TEXT_SIZE);
                        self.apply_theme(svc);
                        if kept {
                            self.apply_text_size(svc);
                        }
                    }
                }
            }
            Gesture::DoubleClick => {
                self.click_released(side);
                // In the menu: nothing (reserved).
                if !self.open && self.app(self.current).wheel_use().double_click {
                    self.app_mut(self.current)
                        .on_wheel(Wheel::DoubleClick, side, svc);
                }
            }
        }
    }

    /// A click ends the press animation, unless the other rim is the one being held.
    fn click_released(&mut self, side: Side) {
        if self.active_rim.is_none_or(|a| a == side) {
            self.rim_released();
        }
    }

    /// Keep track of which rim is active: the first one pressed, until it is let go. Returns whether
    /// `g` belongs to a press of the other rim. Such a press stays the other rim's up to its own
    /// release, also if the active rim is let go first; a deferred click still belongs to it.
    fn follow_rims(&mut self, g: Gesture, side: Side) -> bool {
        let press = &mut self.other_press[side.index()];
        match g {
            Gesture::PressStart => {
                if self.active_rim.is_some_and(|a| a != side) {
                    *press = OtherPress::Held;
                } else {
                    self.active_rim = Some(side);
                    *press = OtherPress::No;
                }
            }
            Gesture::PressEnd => {
                if *press == OtherPress::Held {
                    *press = OtherPress::Released;
                    return true;
                }
                if self.active_rim == Some(side) {
                    self.active_rim = None;
                }
            }
            // A turn is nobody's press.
            Gesture::Turn(_) => return false,
            Gesture::Click | Gesture::DoubleClick | Gesture::LongPressRelease { .. }
                if *press == OtherPress::Released =>
            {
                *press = OtherPress::No;
                return true;
            }
            _ => {}
        }
        *press != OtherPress::No
    }

    /// Take the saved auto-off time (CADR-0066 Decision 3).
    fn apply_auto_off(&mut self, svc: &mut dyn Services) {
        self.auto_off_ms = crate::prefs::auto_off_from_pref(svc.pref_get(PREF_AUTO_OFF_MS));
    }

    fn apply_theme(&mut self, svc: &mut dyn Services) {
        self.dark = crate::prefs::dark_from_pref(svc.pref_get(PREF_THEME));
    }

    fn apply_text_size(&mut self, svc: &mut dyn Services) {
        let size = svc
            .pref_get(PREF_TEXT_SIZE)
            .map(TextSize::from_index)
            .unwrap_or_default();
        self.set_text_size(size);
    }

    /// Turn the demo of the app in front on or off (CADR-0105); true if it is on now. Off while the
    /// menu is open or the device is off: no other app ever gets it.
    pub fn set_demo(&mut self, on: bool, svc: &mut dyn Services) -> bool {
        let on = on && !self.open && !self.is_off();
        self.app_mut(self.current).set_demo(on, svc)
    }

    /// What the app in front says about its keys (CADR-0114), and whether a host lights them now: the
    /// device is on, the menu is closed and the app's instructions are closed.
    pub fn front_keys(
        &self,
    ) -> (
        Option<alloc::rc::Rc<crate::declared_keys::DeclaredKeys>>,
        bool,
    ) {
        let app = self.apps[self.current].app.as_deref();
        let lit = !self.open && !self.is_off() && app.is_some_and(|a| !a.showing_help());
        (app.and_then(|a| a.declared_keys()), lit)
    }

    /// True while the app in front plays its demo, on a device that is on.
    pub fn demo_on(&self) -> bool {
        !self.open
            && !self.is_off()
            && self.apps[self.current]
                .app
                .as_deref()
                .is_some_and(|a| a.demo_on())
    }

    /// Show the Calculator at `size` without saving it (a host's choice, e.g. the embed's
    /// `textSize`). The line, the result and the history stay. `boot` loads the saved size, so a host
    /// sets its own after it.
    pub fn set_text_size(&mut self, size: TextSize) {
        self.text_size = size;
    }

    /// The Calculator's text size now.
    pub fn text_size(&self) -> TextSize {
        self.text_size
    }

    fn rim_released(&mut self) {
        self.press_frames = 0;
        self.hold_charge = None;
    }

    fn open_menu(&mut self, side: Side, svc: &mut dyn Services) {
        self.menu.side = side;
        self.suspend(self.current, svc);
        // A C pressed in the Calculator and still down is used up by the menu.
        if self.on_calculator() {
            self.cancel_c();
        }
        self.open = true;
        self.menu.focus = self.current;
        self.menu.spring = Spring::new();
        self.menu.glide = FocusGlide::default();
        self.menu.needle = NeedleDrop::default();
        self.menu.line_style =
            LineStyle::from_index(svc.pref_get(PREF_MENU_LINE_STYLE).unwrap_or(0));
        self.menu.last_activity_ms = svc.now_ms();
        self.transition = Some(Trans::new(TransitionKind::Open));
    }

    /// Close the menu and bring `idx` to the foreground (resume it). The app that was in front when
    /// the menu opened was suspended then.
    fn leave_menu(&mut self, idx: usize, kind: TransitionKind, svc: &mut dyn Services) {
        self.open = false;
        self.enter(idx, svc);
        self.transition = Some(Trans::new(kind));
        if kind == TransitionKind::Launch {
            self.launch_side = self.menu.side;
            self.menu.needle.start(NEEDLE_REACH_FX);
        }
    }

    /// A host puts `id` in front at once: no menu, no animation (the embed's `open {instant}`). The
    /// app in front is suspended, as when the menu opens. False, and nothing changes, for an
    /// unknown id, an off device, a wheel press in progress, or a C held outside the Calculator (one
    /// held in the Calculator is cancelled, as when the menu opens). `side` is the wheel it counts as
    /// launched with (CADR-0106 decision 15). A click still inside the double-click window reaches the
    /// new app.
    pub fn show_app(&mut self, id: AppId, side: Side, svc: &mut dyn Services) -> bool {
        let svc = &mut self.with_session(svc);
        let Some(idx) = self.apps.iter().position(|a| a.id == id) else {
            return false;
        };
        let c_elsewhere = self.c_down_ms.is_some() && (self.open || !self.on_calculator());
        if self.is_off() || self.active_rim.is_some() || c_elsewhere {
            return false;
        }
        self.boot = None;
        self.transition = None;
        self.launch_side = side;
        self.note_activity(svc);
        if !self.open {
            if self.current == idx {
                return true;
            }
            self.suspend(self.current, svc);
            self.cancel_c();
        }
        self.open = false;
        self.menu.focus = idx;
        self.enter(idx, svc);
        true
    }

    /// Make `idx` resident (building it from its factory if it was evicted), put it in front and
    /// resume it. Launching a third app ends the older non-Calculator one: it was suspended when
    /// the menu opened (a resident app is only ever suspended while not in front), so no second
    /// `on_suspend` is needed; its state is dropped and a later launch builds a fresh one.
    fn enter(&mut self, idx: usize, svc: &mut dyn Services) {
        if idx != 0 {
            if let Some(old) = self.resident_other
                && old != idx
            {
                self.evict(old, svc);
            }
            self.resident_other = Some(idx);
            // The Calculator was suspended, and so has saved (CADR-0117 decision 4).
            self.calc_reloaded = false;
            if self.apps[0].make.is_some() {
                self.evict(0, svc);
            }
        }
        if idx == 0 && self.apps[0].app.is_none() {
            self.make_room(svc);
        }
        if self.apps[idx].app.is_none() {
            #[allow(clippy::expect_used, reason = "audited: the case is ruled out just above")]
            let make = self.apps[idx]
                .make
                .expect("an app that is not loaded has a factory");
            let mut app = make();
            if self.off {
                app.on_sleep(svc); // an installer may do this while the device is off
            }
            self.apps[idx].app = Some(app);
        }
        self.current = idx;
        self.io_reset_failed = false;
        self.evals.clear();
        self.give_vars(idx);
        self.app_mut(idx).on_resume(svc);
        self.give_link();
        self.note_refused(idx, false);
    }

    fn menu_turn(&mut self, n: i16) {
        let len = self.apps.len();
        for _ in 0..n.unsigned_abs() {
            if n > 0 {
                // Toward the top of the device: focus index down (§15.9 rule 6).
                if self.menu.focus > 0 {
                    self.menu.focus -= 1;
                    self.menu.glide.start(-1, ROW_GAP_FX);
                } else {
                    self.menu.spring.detent(-1);
                }
            } else if self.menu.focus + 1 < len {
                self.menu.focus += 1;
                self.menu.glide.start(1, ROW_GAP_FX);
            } else {
                self.menu.spring.detent(1);
            }
        }
    }

    /// One keypad input (`Encoder` inputs are the legacy path and map to `Turn(±1)` / `Click`).
    /// The shell times a held C itself (`HOLD_OFF_MS`: off; a short press: one `Key(C)` on release,
    /// none in the menu, where C only switches to the Calculator). `=` in the menu launches.
    pub fn input(&mut self, input: Input, svc: &mut dyn Services) {
        let svc = &mut self.with_session(svc);
        self.input_inner(input, svc);
        self.pump(svc);
    }

    fn input_inner(&mut self, input: Input, svc: &mut dyn Services) {
        self.boot = None; // the first key ends the boot and is delivered below (§16.3)
        let now = svc.now_ms();
        if self.open {
            self.menu.last_activity_ms = now;
        }
        if self.is_off() {
            // Any key wakes into exactly where you were, and is consumed. A release is not a wake.
            if !matches!(input, Input::KeyUp(_)) {
                self.wake(svc);
                // The C that woke it is used up.
                if input == Input::KeyDown(Key::C) {
                    self.c_down_ms = None;
                    self.c_swallow_up = true;
                }
                return;
            }
        }
        if input == Input::KeyDown(Key::C) && self.c_down_ms.is_some() {
            return; // a repeat of the press already seen
        }
        if input != Input::KeyUp(Key::C) {
            self.note_activity(svc);
        }
        if self.mute_key(input, svc) {
            return;
        }
        if let Input::Key(k) | Input::KeyDown(k) = input {
            // Key sounds are the Calculator's own (the maintainer, 2026-11-24): an app, the menu,
            // Preferences and About make none.
            if !self.open && self.current == 0 {
                self.queue_key_sound(k, svc);
            }
        }
        match input {
            // Legacy tokens keep their meaning in the Calculator (REPL convention): `Cw` = newer /
            // cursor right = `Turn(-1)`, `Ccw` = older / cursor left = `Turn(+1)`.
            Input::Encoder(EncoderEvent::Cw) => {
                return self.gesture_inner(Gesture::Turn(-1), Side::Right, svc);
            }
            Input::Encoder(EncoderEvent::Ccw) => {
                return self.gesture_inner(Gesture::Turn(1), Side::Right, svc);
            }
            Input::Encoder(EncoderEvent::Press) => {
                return self.gesture_inner(Gesture::Click, Side::Right, svc);
            }
            _ => {}
        }
        // A C release belongs to the shell first: it clears the hold timer and a swallowed press,
        // whichever app is in front now (the press may have started in the menu).
        if input == Input::KeyUp(Key::C) {
            let was_down = self.c_down_ms.take().is_some();
            if core::mem::take(&mut self.c_swallow_up) {
                return;
            }
            if was_down && !self.open {
                if self.on_calculator() {
                    self.app_mut(0).on_key(Input::Key(Key::C), svc);
                } else {
                    self.c_short(svc);
                }
            }
            return;
        }
        if self.on_calculator() && !self.open {
            // The Calculator acts only on C's release (handled above); other releases
            // (CADR-0077) stop here, so they neither reset the editor's hint scroll nor redraw.
            if matches!(input, Input::KeyUp(_)) {
                return;
            }
            // SHIFT then C is AC on every path: nothing to hold for, act at once.
            let latched = self.app(0).shift_latched();
            match input {
                Input::KeyDown(Key::C) => {
                    // A new press: nothing of an earlier one is left over.
                    self.c_swallow_up = latched;
                    if !latched {
                        self.c_down_ms = Some(now);
                        return;
                    }
                    self.app_mut(0).on_key(Input::Key(Key::C), svc);
                }
                Input::Hold(Key::C) if !latched => self.power_off_inner(svc),
                Input::Hold(k) => self.app_mut(0).on_key(Input::Key(k), svc),
                // C is still down and another input arrives (a chord): the C acts first.
                _ => {
                    self.c_chord(svc);
                    self.app_mut(0).on_key(input, svc);
                }
            }
            return;
        }
        match input {
            Input::Hold(Key::C) => {
                // Same as the device path (KeyDown then 2 s): C in the menu switches to the
                // Calculator, then the device goes off.
                if self.open {
                    self.leave_menu(0, TransitionKind::Return, svc);
                }
                self.power_off_inner(svc);
            }
            Input::KeyDown(Key::C) => {
                self.c_down_ms = Some(now);
                // A new press: nothing of an earlier one is left over.
                self.c_swallow_up = self.open;
                if self.open {
                    self.leave_menu(0, TransitionKind::Return, svc);
                }
            }
            Input::Key(Key::C) if !self.open => self.c_short(svc),
            Input::Key(Key::C) if self.open => self.leave_menu(0, TransitionKind::Return, svc),
            Input::Key(Key::Eq) if self.open => {
                self.leave_menu(self.menu.focus, TransitionKind::Launch, svc)
            }
            // Other keys do nothing in the menu (and never reach an app behind it).
            _ if self.open => {}
            // A release of any key but C reaches the app in front (CADR-0077: key up events, so a
            // held key can move a game piece); C's release is the shell's own (above). Everything
            // else reaches the app raw.
            other => self.app_mut(self.current).on_key(other, svc),
        }
    }

    /// SHIFT+0 mutes and unmutes, whatever is in front (ASK-0104): 0 while SHIFT is down, or in the
    /// Calculator while SHIFT is latched. True: the key is used up. SHIFT itself goes on to the app.
    fn mute_key(&mut self, input: Input, svc: &mut dyn Services) -> bool {
        match input {
            Input::Key(Key::Digit(0)) | Input::KeyDown(Key::Digit(0)) => {
                let latched = self.on_calculator() && !self.open && self.app(0).shift_latched();
                if !latched && !self.shift_held {
                    self.mute_up = false;
                    return false;
                }
                if latched {
                    // Use the latch up, without a sound or a change.
                    self.app_mut(0).on_key(input, svc);
                }
                self.mute_up = true;
                let on = !crate::prefs::sound_from_pref(svc.pref_get(PREF_SOUND));
                svc.pref_set(PREF_SOUND, on as u32);
                svc.pref_set(PREF_MUTE_HINT, 1); // they know it
                self.show_sound(
                    if on {
                        SoundToast::On
                    } else {
                        SoundToast::Muted
                    },
                    svc,
                );
                if on {
                    if self.sound_cues.len() >= SOUND_CUE_CAP {
                        self.sound_cues.remove(0);
                    }
                    self.sound_cues.push(SoundCue::Click);
                }
                self.app_mut(self.current).on_mute(svc);
                true
            }
            Input::KeyUp(Key::Digit(0)) => core::mem::take(&mut self.mute_up),
            // A second SHIFT with no release between is a cancelled latch (key notation has no
            // releases).
            Input::Key(Key::Shift) | Input::KeyDown(Key::Shift) => {
                self.shift_held = !self.shift_held;
                false
            }
            Input::KeyUp(Key::Shift) => {
                self.shift_held = false;
                false
            }
            Input::Key(_) | Input::KeyDown(_) | Input::Hold(_) => {
                self.shift_held = false;
                false
            }
            _ => false,
        }
    }

    fn show_sound(&mut self, toast: SoundToast, svc: &mut dyn Services) {
        let ms = match toast {
            SoundToast::Hint => HINT_TOAST_MS,
            _ => SOUND_TOAST_MS,
        };
        self.sound_toast = Some((toast, svc.now_ms() + ms));
    }

    /// Whether this host shows "SHIFT 0 mutes" once, at the first sound an app makes while a person
    /// plays. Off unless a host with a speaker asks: a page's embed starts silent.
    pub fn set_mute_hint(&mut self, on: bool) {
        self.mute_hint = on;
    }

    /// One cue for one physical press (CONTRACTS §19.12): the preference is read now; missing or
    /// Off queues nothing. The queue keeps the newest `SOUND_CUE_CAP` cues.
    fn queue_key_sound(&mut self, key: Key, svc: &mut dyn Services) {
        let cue = match svc.pref_get(PREF_KEY_SOUND) {
            Some(1) => SoundCue::Click,
            Some(2) => SoundCue::Tone(key),
            _ => return,
        };
        if self.sound_cues.len() >= SOUND_CUE_CAP {
            self.sound_cues.remove(0);
        }
        self.sound_cues.push(cue);
    }

    /// A short C in a non-Calculator app (§15.9 rule 12): at the app's root it returns to the
    /// Calculator (suspending the app) and is not delivered; below the root the app gets
    /// `Input::Key(Key::C)` and backs out one level.
    fn c_short(&mut self, svc: &mut dyn Services) {
        if self.app(self.current).at_root() {
            let from = self.current;
            self.suspend(from, svc);
            self.enter(0, svc);
            let mut t = Trans::new(TransitionKind::Return);
            t.from_app = Some(from);
            self.transition = Some(t);
        } else {
            self.app_mut(self.current).on_key(Input::Key(Key::C), svc);
        }
    }

    /// Advance the frame clock (`FRAME_MS`) from `svc.now_ms()`: ticks the Calculator every time
    /// (saves) and the foreground app too; handles auto-off, the 15 s menu idle return, a held C and
    /// the animation frames.
    pub fn tick(&mut self, svc: &mut dyn Services) {
        let svc = &mut self.with_session(svc);
        let now = svc.now_ms();
        if let Some(t) = self.c_down_ms
            && now.saturating_sub(t) >= HOLD_OFF_MS
        {
            self.c_down_ms = None;
            self.c_swallow_up = true;
            self.power_off_inner(svc);
        }
        let idle = now.saturating_sub(*self.last_input_ms.get_or_insert(now));
        if !self.off && self.auto_off_ms > 0 && idle >= self.auto_off_ms {
            self.power_off_inner(svc);
        }
        if self.open && now.saturating_sub(self.menu.last_activity_ms) >= MENU_IDLE_MS {
            self.leave_menu(self.current, TransitionKind::Return, svc);
        }
        if self.sound_toast.is_some_and(|(_, until)| now >= until) {
            self.sound_toast = None;
        }
        if self.mute_hint && self.sound_owner.is_some() && !self.demo_on() {
            if svc.pref_get(PREF_MUTE_HINT) == Some(1) {
                self.mute_hint = false;
            } else if crate::prefs::sound_from_pref(svc.pref_get(PREF_SOUND)) {
                self.mute_hint = false;
                svc.pref_set(PREF_MUTE_HINT, 1);
                self.show_sound(SoundToast::Hint, svc);
            }
        }
        // The Calculator is ticked in the background too (its saves), while it is loaded.
        if let Some(a) = self.apps[0].app.as_deref_mut() {
            a.tick(svc);
        }
        if !self.open && self.current != 0 {
            self.app_mut(self.current).tick(svc);
            if self.demo_on() {
                self.note_activity(svc); // a demo keeps the device awake
            }
        }
        match self.next_frame_ms {
            None => self.next_frame_ms = Some(now + FRAME_MS),
            Some(t) if now >= t => {
                let behind = (now - t) / FRAME_MS;
                for _ in 0..(behind + 1).min(4) {
                    self.step_frame();
                }
                self.next_frame_ms = Some(t + (behind + 1) * FRAME_MS);
            }
            Some(_) => {}
        }
        self.last_now_ms = now;
        self.poll_power(now, svc);
        self.pump(svc);
        self.step_notices(now);
    }

    /// The evaluator that runs apps' `:eval` requests (§20.2). It is the shell's: an evicted app
    /// leaves it as it is.
    /// The saved session is put into it (a fresh one): the key `session`, or at the first start the
    /// snapshot of the Rust Calculator, which stays.
    pub fn set_evaluator(&mut self, mut e: Evaluator, svc: &mut dyn Services) {
        let saved = svc.store_get(AppId::CALCULATOR.as_str(), SESSION_KEY);
        let old = match &saved {
            Some(b) => {
                e.restore_session(b);
                false
            }
            None => svc.load_state().is_some_and(|b| e.restore_session(&b)),
        };
        self.person = Some(Person {
            eval: Rc::new(RefCell::new(e)),
            dirty: Rc::new(Cell::new(old)),
        });
        self.give_vars(0);
    }

    pub fn evaluator(&self) -> Option<core::cell::Ref<'_, Evaluator>> {
        self.person.as_ref().map(|p| p.eval.borrow())
    }

    /// Save the session alone, if it changed and no save of the Calculator took it along. `svc` is
    /// `with_session`'s, which adds it.
    fn save_session(&mut self, svc: &mut dyn Services) {
        let dirty = |s: &Shell| s.person.as_ref().is_some_and(|p| p.dirty.get());
        if dirty(self) {
            let app = AppId::CALCULATOR.as_str();
            let _ = svc.store_commit(app, &mut core::iter::empty());
            if dirty(self) {
                self.add_refusal(0, false);
            }
        }
    }

    /// Tell app `i` what `ans` and `m` are now.
    fn give_vars(&mut self, i: usize) {
        if let (Some(p), Some(a)) = (&self.person, self.apps[i].app.as_deref_mut()) {
            let e = p.eval.borrow();
            a.set_eval_vars(e.ans(), e.memory_nonzero());
        }
    }

    /// Answer a request of the front app.
    fn answer(&mut self, id: i64, answer: EvalAnswer, svc: &mut dyn Services) {
        self.give_vars(self.current);
        self.app_mut(self.current).on_eval(id, answer, svc);
    }

    /// Take the front app's requests and refused saves, and run the oldest request (§20.2).
    fn pump(&mut self, svc: &mut dyn Services) {
        let failed = self.apps[self.current]
            .app
            .as_deref()
            .is_some_and(|a| a.failed());
        if !self.io_reset_failed && failed {
            self.io_reset_failed = true;
            reset_io(svc);
        }
        self.note_refused(self.current, false);
        self.reload_calculator(svc);
        if self.open || self.off {
            return;
        }
        // At most so many: an app may ask again in its answer.
        for _ in 0..MAX_ASKS {
            let Some(r) = self.app_mut(self.current).take_eval() else {
                break;
            };
            match r {
                EvalRequest::Start { id, src, bind } => {
                    if crate::mem::reserve(&mut self.evals, 1).is_ok() {
                        self.evals.push((id, src, bind));
                    } else {
                        let e = EvalAnswer::Error(crate::Error::OutOfMemory.to_string());
                        self.answer(id, e, svc);
                    }
                }
                EvalRequest::Cancel { id } => {
                    if let Some(i) = self.evals.iter().position(|e| e.0 == id) {
                        self.evals.remove(i);
                        self.answer(id, EvalAnswer::Cancelled, svc);
                    }
                }
            }
        }
        if self.evals.is_empty() {
            return;
        }
        let (id, src, bind) = self.evals.remove(0);
        let now = svc.now_ms();
        let answer = match &self.person {
            Some(p) => {
                p.dirty.set(true);
                p.eval.borrow_mut().run(&src, bind, now)
            }
            None => EvalAnswer::Error("no evaluator".to_string()),
        };
        self.answer(id, answer, svc);
        self.note_refused(self.current, false);
        self.reload_calculator(svc);
    }

    /// The Calculator loads beside the person's data: the other app gives way (CADR-0146), unless it
    /// is the one the person sees, or the menu came from it.
    fn make_room(&mut self, svc: &mut dyn Services) {
        if crate::mem::in_use() + CALCULATOR_NEEDS <= crate::mem::SOFT_LIMIT {
            return;
        }
        if let Some(old) = self
            .resident_other
            .take_if(|i| *i != self.current || !self.open)
        {
            self.evict(old, svc);
        }
    }

    /// A Calculator that failed is loaded again, once; a second time it keeps its error screen until
    /// the person leaves it and comes back (§20.5). One with no factory stays as it is.
    fn reload_calculator(&mut self, svc: &mut dyn Services) {
        let failed = self.apps[0].app.as_deref().is_some_and(|a| a.failed());
        let Some(make) = self.apps[0].make.filter(|_| failed) else {
            return;
        };
        if self.off || self.calc_reloaded {
            return;
        }
        self.calc_reloaded = true;
        if self.current == 0 {
            self.io_reset_failed = false;
        }
        self.evict(0, svc);
        self.make_room(svc);
        self.apps[0].app = Some(make());
        if self.current == 0 {
            self.evals.clear();
            if !self.open {
                self.give_vars(0);
                self.app_mut(0).on_resume(svc);
                self.give_link();
            }
        }
    }

    /// The app leaves the front: its waiting evaluations end, and it is suspended.
    fn suspend(&mut self, i: usize, svc: &mut dyn Services) {
        if i == self.current {
            for (id, _, _) in core::mem::take(&mut self.evals) {
                self.answer(id, EvalAnswer::Cancelled, svc);
            }
        }
        self.app_mut(i).on_suspend(svc);
        if i == self.current {
            self.app_mut(i).set_link(None);
            reset_io(svc);
        }
        self.note_refused(i, false);
        if i == 0 {
            self.save_session(svc);
        }
    }

    /// Drop the state of app `i`, with one last try for its refused saves (CADR-0058 decision 4).
    fn evict(&mut self, i: usize, svc: &mut dyn Services) {
        if let Some(a) = self.apps[i].app.as_deref_mut() {
            a.set_link(None);
            a.retry_saves(svc);
        }
        self.note_refused(i, true);
        if self.apps[i].app.take().is_some() && i == self.current {
            reset_io(svc);
        }
    }

    fn note_refused(&mut self, i: usize, lost: bool) {
        let e = &mut self.apps[i];
        let Some(a) = e.app.as_deref_mut() else {
            return;
        };
        if a.take_refused().is_some() {
            self.add_refusal(i, lost);
        }
    }

    fn add_refusal(&mut self, i: usize, lost: bool) {
        let e = &self.apps[i];
        let at = match self.refusals.iter().position(|r| r.id == e.id) {
            Some(at) => at,
            None => {
                if crate::mem::reserve(&mut self.refusals, 1).is_err() {
                    return;
                }
                self.refusals.push(Refusal {
                    id: e.id,
                    name: e.name.clone(),
                    shown_ms: None,
                    waiting: 0,
                    lost: false,
                });
                self.refusals.len() - 1
            }
        };
        let r = &mut self.refusals[at];
        r.waiting = r.waiting.saturating_add(1);
        r.lost |= lost;
    }

    /// Show the notice that is due, one at a time; none while off.
    fn step_notices(&mut self, now: u64) {
        if self.notice.is_some_and(|(_, until)| now >= until) {
            self.notice = None;
        }
        // One thing at a time in the middle of the screen.
        let busy = self.notice.is_some() || self.sound_toast.is_some();
        if self.off || self.boot.is_some() || busy {
            return;
        }
        let front = self.apps[self.current].id;
        let due = |r: &&mut Refusal| {
            r.waiting > 0
                && (r.lost
                    || r.shown_ms
                        .is_none_or(|t| now.saturating_sub(t) >= SAVE_NOTICE_EVERY_MS))
        };
        let Some(r) = self.refusals.iter_mut().find(due) else {
            return;
        };
        let mut text = String::from(if r.lost { "Lost" } else { "Not saved" });
        if r.waiting > 1 {
            text.push_str(&alloc::format!(" ({})", r.waiting));
        }
        if r.id != front || self.open || r.lost {
            text.push_str(": ");
            text.push_str(&r.name);
        }
        r.shown_ms = Some(now);
        r.waiting = 0;
        r.lost = false;
        self.notice = Some((NoticeText::new(&text), now + SAVE_NOTICE_MS));
    }

    /// Poll `svc.power()` and detect the §16.4 events. A change of `plugged` (or of the derived
    /// `is_full`) is confirmed only once it has stayed for `POWER_DEBOUNCE_MS`; one that reverts
    /// before that fires nothing. The first poll sets the baseline. While off or booting the
    /// confirmed facts still follow but no animation starts (dropped, not queued).
    fn poll_power(&mut self, now: u64, svc: &mut dyn Services) {
        let polled = svc.power();
        self.power.state = polled;
        let Some(p) = polled else {
            self.power.forget();
            return;
        };
        let plugged = p.plugged || p.charging;
        let full = p.is_full();
        if self.is_off() {
            // Changes made while off are not events: the first poll after wake is a new baseline.
            self.power.plugged = None;
            self.power.plug_since = None;
            self.power.full_since = None;
            self.power.anim = None;
            return;
        }
        let Some(confirmed) = self.power.plugged else {
            self.power.plugged = Some(plugged);
            self.power.full = full;
            self.power.full_played = full;
            return;
        };
        let may_play = self.boot.is_none();
        if !may_play {
            self.power.anim = None;
        }
        let mut fire = None;
        if plugged != confirmed {
            let since = *self.power.plug_since.get_or_insert(now);
            if now.saturating_sub(since) >= motion::POWER_DEBOUNCE_MS {
                self.power.plugged = Some(plugged);
                self.power.plug_since = None;
                if !plugged {
                    self.power.full_played = false;
                }
                fire = Some(if plugged {
                    PowerAnimKind::PlugIn
                } else {
                    PowerAnimKind::Unplug
                });
            }
        } else {
            self.power.plug_since = None;
        }
        if full != self.power.full {
            let since = *self.power.full_since.get_or_insert(now);
            if now.saturating_sub(since) >= motion::POWER_DEBOUNCE_MS {
                self.power.full = full;
                self.power.full_since = None;
                // Plugging in an already full battery plays only the plug-in.
                if full {
                    if fire.is_none() && !self.power.full_played {
                        fire = Some(PowerAnimKind::Full);
                    }
                    self.power.full_played = true;
                }
            }
        } else {
            self.power.full_since = None;
        }
        if let Some(kind) = fire
            && may_play
        {
            self.power.anim = Some((kind, 0)); // replaces a running one
        }
    }

    fn step_frame(&mut self) {
        if let Some(b) = self.boot.as_mut() {
            b.frame += 1;
            if b.frame >= motion::BOOT_FRAMES {
                self.boot = None;
            }
        }
        if let Some((kind, f)) = self.power.anim {
            self.power.anim = (f + 1 < power_anim_frames(kind)).then_some((kind, f + 1));
        }
        self.menu.spring.step_frame();
        self.menu.glide.step_frame();
        self.menu.needle.step_frame();
        if self.press_frames > 0 {
            self.press_frames = self.press_frames.saturating_add(1);
        }
        if self.menu.needle.landed()
            && let Some(t) = self.transition.as_mut()
        {
            t.landed = true; // the launch animation starts as the needle lands
        }
        if let Some(t) = self.transition.as_mut()
            && t.landed
        {
            t.frame += 1;
            if t.frame >= TRANSITION_FRAMES {
                self.transition = None;
            }
        }
    }

    /// An app's view; Preferences gets the layout of the menu that launched it.
    fn sided_view(&self, i: usize) -> AppView<'_> {
        let mut view = self.app(i).view();
        if let AppView::Prefs(p) = &mut view {
            p.side = self.launch_side;
        }
        view
    }

    fn app_view(&self) -> ShellView<'_> {
        ShellView::App {
            view: self.sided_view(self.current),
            hold_charge: if self.open { None } else { self.hold_charge },
            press_sink: self.sink(),
        }
    }

    fn sink(&self) -> Fx {
        if self.press_frames > 0 {
            motion::press_sink(self.press_frames)
        } else {
            0
        }
    }

    fn menu_view(&self) -> ShellView<'_> {
        ShellView::Menu(MenuView {
            items: self.apps.iter().map(|a| a.name.as_str()).collect(),
            focus: self.menu.focus,
            motion: ListMotion {
                // Bumper and list move as one body (§15.9 rule 13): the spring's signed offset
                // is `+pull` at the top bumper, `-pull` at the bottom.
                list_dy: self
                    .menu
                    .glide
                    .offset()
                    .saturating_add(self.menu.spring.signed_offset()),
                bumper: self
                    .menu
                    .spring
                    .end()
                    .map(|e| (e, self.menu.spring.offset())),
                needle_x: self.menu.needle.offset(),
                press_sink: if self.open { self.sink() } else { 0 },
            },
            hold_charge: if self.open { self.hold_charge } else { None },
            line_style: self.menu.line_style,
            side: self.menu.side,
        })
    }

    /// The current screen. While off it is the Calculator's off view (blank), wherever you are.
    pub fn view(&self) -> ShellView<'_> {
        if self.is_off() {
            return ShellView::App {
                view: AppView::Calculator(crate::editor::View {
                    off: true,
                    ..Default::default()
                }),
                hold_charge: None,
                press_sink: 0,
            };
        }
        if let Some(b) = &self.boot {
            return ShellView::Boot {
                frame: b.frame,
                frames: motion::BOOT_FRAMES,
                name: b.name.clone(),
                art: b.art,
                to: Box::new(self.app_view()),
            };
        }
        match &self.transition {
            Some(t) => {
                // An app that gave way (`make_room`) has no picture left: the fade starts blank.
                let from_app = t.from_app.map(|i| ShellView::App {
                    view: match &self.apps[i].app {
                        Some(_) => self.sided_view(i),
                        None => AppView::Draw(&[]),
                    },
                    hold_charge: None,
                    press_sink: 0,
                });
                #[allow(clippy::unwrap_used, reason = "audited: the case is ruled out just above")]
                let (from, to) = match t.kind {
                    _ if from_app.is_some() => (from_app.unwrap(), self.app_view()),
                    TransitionKind::Open => (self.app_view(), self.menu_view()),
                    TransitionKind::Launch | TransitionKind::Return => {
                        (self.menu_view(), self.app_view())
                    }
                };
                ShellView::Transition {
                    kind: t.kind,
                    frame: t.frame,
                    frames: TRANSITION_FRAMES,
                    from: Box::new(from),
                    to: Box::new(to),
                }
            }
            None if self.open => self.menu_view(),
            None => self.app_view(),
        }
    }

    /// The status-strip data for the renderer (§16): the battery glyph and the running power
    /// animation, drawn over EVERY `view()` except while off. The battery comes from the last
    /// polled `PowerState` (`None` when the target reports none: no glyph, no animation). `low`
    /// is level <= `LOW_BATTERY_PCT` and not plugged / charging; `blink_on` follows the clock the
    /// shell last saw at `NEARLY_DEAD_PCT` or less (else, and during a power animation, always true). The renderer draws the glyph
    /// only while `low` or during a power animation.
    pub fn status(&self) -> StatusView {
        let battery = self.power.state.map(|p| {
            // The debounced plugged fact (raw only before the first baseline), so the mark and
            // the PlugIn / Unplug animation agree.
            let plugged = self.power.plugged.unwrap_or(p.plugged || p.charging);
            let low = p.level_pct <= motion::LOW_BATTERY_PCT && !plugged;
            BatteryView {
                step: BatteryStep::from_pct(p.level_pct),
                charging: plugged,
                low,
                blink_on: !low
                    || self.power.anim.is_some()
                    || p.level_pct > motion::NEARLY_DEAD_PCT
                    || motion::blink_on(self.last_now_ms),
            }
        });
        let power_anim = if self.power.state.is_some() {
            self.power.anim.map(|(kind, frame)| PowerAnim {
                kind,
                frame,
                frames: power_anim_frames(kind),
            })
        } else {
            None
        };
        StatusView {
            text_size: self.text_size,
            dark: self.dark,
            battery,
            power_anim,
            sound_toast: self.sound_toast.map(|(t, _)| t),
            save_notice: self.notice.map(|(t, _)| t),
        }
    }

    /// Whether the recognizer should wait out the double-click window: the foreground app's
    /// `wheel_use().double_click`; always false in the menu. The driver passes it to
    /// `WheelRecognizer::set_uses_double_click` after every call that can change it.
    pub fn uses_double_click(&self) -> bool {
        !self.open && self.app(self.current).wheel_use().double_click
    }

    /// The foreground app (even while the menu is open: the app it came from).
    pub fn current_id(&self) -> AppId {
        self.apps[self.current].id
    }

    pub fn menu_open(&self) -> bool {
        self.open
    }

    /// The foreground app's next wake (`App::next_wake_ms`) while it is in front and the menu is
    /// closed; `None` otherwise. A suspended app gets no frames (CADR-0066 Decision 3). The
    /// shell's own animations are reported by its view, as before.
    pub fn app_next_wake_ms(&self, now: u64) -> Option<u64> {
        // The note about the sound goes by itself.
        let notice = self.notice.map(|(_, until)| until);
        // A waiting evaluation is the next tick's.
        let eval = (!self.off && !self.evals.is_empty()).then_some(now);
        let sound = self.sound_toast.map(|(_, until)| until);
        let toast = [notice, eval, sound].into_iter().flatten().min();
        if self.open {
            return toast;
        }
        let app = self.apps[self.current]
            .app
            .as_deref()
            .and_then(|a| a.next_wake_ms(now));
        app.into_iter().chain(toast).min()
    }

    /// The focused menu row's app (meaningful while the menu is open).
    pub fn focus_id(&self) -> AppId {
        self.apps[self.menu.focus].id
    }

    /// App ids in menu order.
    pub fn app_ids(&self) -> Vec<AppId> {
        self.apps.iter().map(|a| a.id).collect()
    }

    /// The apps kept in memory: the Calculator plus at most one other (A5).
    pub fn resident_ids(&self) -> Vec<AppId> {
        self.apps
            .iter()
            .filter(|a| a.app.is_some())
            .map(|a| a.id)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::MemoryServices;

    #[test]
    fn the_session_wrapper_passes_host_calls_through() {
        use crate::services::{HostDone, HostOp};
        let mut inner = crate::MemoryServices::default();
        inner.host_replies.push_back(Ok(HostDone::Data(b"page".to_vec())));
        let mut wrapped = WithSession { svc: &mut inner, person: None };
        let read = HostOp::FileRead { app: "user/reader", name: "book.idx" };
        assert_eq!(wrapped.host(read), Ok(HostDone::Data(b"page".to_vec())));
        assert!(wrapped.host_poll("user/reader").is_none());
        assert!(inner.host_log.iter().any(|l| l.contains("book.idx")), "the host saw the call");
    }

    use crate::transcript::parse_steps;
    use crate::view::{AboutView, End};
    use crate::wheel::WheelUse;
    use alloc::format;
    use alloc::rc::Rc;
    use alloc::vec;
    use core::cell::RefCell;
    use core::marker::PhantomData;

    type Log = Rc<RefCell<Vec<String>>>;

    std::thread_local! {
        /// Probe apps log here (factories are plain `fn`s and cannot capture).
        static LOG: Log = Default::default();
    }

    fn log() -> Log {
        LOG.with(|l| l.clone())
    }

    trait Spec {
        const ID: &'static str;
        const NAME: &'static str;
    }
    struct Prefs;
    struct AboutS;
    struct A;
    struct B;
    impl Spec for Prefs {
        const ID: &'static str = "system/preferences";
        const NAME: &'static str = "Preferences";
    }
    impl Spec for AboutS {
        const ID: &'static str = "system/about";
        const NAME: &'static str = "About";
    }
    impl Spec for A {
        const ID: &'static str = "user/a";
        const NAME: &'static str = "A";
    }
    impl Spec for B {
        const ID: &'static str = "user/b";
        const NAME: &'static str = "B";
    }

    /// A recording app: logs construction, suspend / resume, wheel and key calls.
    struct Probe<S: Spec>(PhantomData<S>);

    fn make<S: Spec + 'static>() -> Box<dyn App> {
        log().borrow_mut().push(format!("{} new", S::NAME));
        Box::new(Probe::<S>(PhantomData))
    }

    impl<S: Spec> App for Probe<S> {
        fn id(&self) -> AppId {
            AppId(S::ID)
        }
        fn name(&self) -> &str {
            S::NAME
        }
        fn wheel_use(&self) -> WheelUse {
            WheelUse {
                turn: true,
                click: true,
                double_click: false,
            }
        }
        fn on_wheel(&mut self, ev: Wheel, side: Side, _: &mut dyn Services) {
            let l = if side == Side::Left { " left" } else { "" };
            log()
                .borrow_mut()
                .push(format!("{} wheel {ev:?}{l}", S::NAME));
        }
        fn on_key(&mut self, input: Input, _: &mut dyn Services) {
            log()
                .borrow_mut()
                .push(format!("{} key {input:?}", S::NAME));
        }
        fn tick(&mut self, _: &mut dyn Services) {}
        fn on_suspend(&mut self, _: &mut dyn Services) {
            log().borrow_mut().push(format!("{} suspend", S::NAME));
        }
        fn on_resume(&mut self, _: &mut dyn Services) {
            log().borrow_mut().push(format!("{} resume", S::NAME));
        }
        fn view(&self) -> AppView<'_> {
            AppView::About(AboutView {
                title: "(about)",
                page: 0,
                pages: 1,
                lines: [S::NAME.to_string(), String::new()],
            })
        }
        fn at_root(&self) -> bool {
            AT_ROOT.with(|r| r.get())
        }
    }

    std::thread_local! {
        static AT_ROOT: core::cell::Cell<bool> = const { core::cell::Cell::new(true) };
    }

    fn std_shell() -> Shell {
        log().borrow_mut().clear();
        let sh = Shell::new(
            Box::new(Calculator::new(Editor::new())),
            // Deliberately shuffled: `new` fixes the order.
            vec![make::<AboutS> as AppFactory, make::<Prefs>],
        )
        .unwrap();
        log().borrow_mut().clear();
        sh
    }

    fn names(sh: &Shell) -> Vec<String> {
        match sh.view() {
            ShellView::Menu(m) => m.items.iter().map(|s| s.to_string()).collect(),
            ShellView::Transition { to, from, .. } => match (*from, *to) {
                (ShellView::Menu(m), _) | (_, ShellView::Menu(m)) => {
                    m.items.iter().map(|s| s.to_string()).collect()
                }
                _ => panic!("no menu in transition"),
            },
            _ => panic!("not a menu"),
        }
    }

    fn focus(sh: &Shell) -> usize {
        sh.menu.focus
    }

    fn entry(sh: &Shell) -> String {
        sh.editor().view().buffer.to_string()
    }

    fn run(sh: &mut Shell, svc: &mut MemoryServices, s: &str) {
        for st in parse_steps(s).unwrap() {
            sh.step(st, svc);
        }
    }

    fn run_shared(sh: &mut Shell, svc: &mut dyn Services, s: &str) {
        for st in parse_steps(s).unwrap() {
            sh.step(st, svc);
        }
    }

    fn frames(sh: &mut Shell, svc: &mut MemoryServices, n: usize) {
        for _ in 0..n {
            svc.tick(FRAME_MS);
            sh.tick(svc);
        }
    }

    fn to_about(sh: &mut Shell, svc: &mut MemoryServices) {
        run(sh, svc, "LONG TURN-2 CLICK");
        assert_eq!(sh.current_id(), AppId::ABOUT);
    }

    // ---- evaluations and refused saves (CONTRACTS §20.2, CADR-0058) ----

    #[derive(Default)]
    struct EvalApp {
        asks: Vec<EvalRequest>,
        got: Vec<String>,
        refuse: bool,
        refused: u32,
    }

    std::thread_local! {
        static EV: core::cell::RefCell<EvalApp> = core::cell::RefCell::default();
    }

    struct Asker;
    impl App for Asker {
        fn id(&self) -> AppId {
            AppId("user/asker")
        }
        fn name(&self) -> &str {
            "Asker"
        }
        fn wheel_use(&self) -> WheelUse {
            WheelUse::default()
        }
        fn on_wheel(&mut self, _: Wheel, _: Side, _: &mut dyn Services) {}
        fn on_key(&mut self, _: Input, _: &mut dyn Services) {}
        fn tick(&mut self, _: &mut dyn Services) {}
        fn on_suspend(&mut self, _: &mut dyn Services) {
            EV.with_borrow_mut(|e| e.got.push("suspend".into()));
        }
        fn on_resume(&mut self, _: &mut dyn Services) {
            EV.with_borrow_mut(|e| e.got.push("resume".into()));
        }
        fn view(&self) -> AppView<'_> {
            AppView::Draw(&[])
        }
        fn take_eval(&mut self) -> Option<EvalRequest> {
            EV.with_borrow_mut(|e| (!e.asks.is_empty()).then(|| e.asks.remove(0)))
        }
        fn on_eval(&mut self, id: i64, a: EvalAnswer, _: &mut dyn Services) {
            let a = match a {
                EvalAnswer::Done { printed, .. } => printed,
                EvalAnswer::Error(e) => e,
                EvalAnswer::Cancelled => "cancelled".into(),
            };
            EV.with_borrow_mut(|e| e.got.push(alloc::format!("{id}={a}")));
        }
        fn set_eval_vars(&mut self, ans: Option<&str>, m: Option<bool>) {
            EV.with_borrow_mut(|e| e.got.push(alloc::format!("vars {ans:?} {m:?}")));
        }
        fn take_refused(&mut self) -> Option<(Vec<String>, SaveError)> {
            EV.with_borrow_mut(|e| {
                let r = e.refused > 0;
                e.refused = e.refused.saturating_sub(1);
                r.then(|| (Vec::new(), SaveError::Failed))
            })
        }
        fn retry_saves(&mut self, _: &mut dyn Services) {
            EV.with_borrow_mut(|e| e.refused += u32::from(e.refuse));
        }
    }

    fn asker() -> (Shell, MemoryServices) {
        EV.with_borrow_mut(|e| *e = EvalApp::default());
        let mut sh = std_shell();
        sh.register(|| Box::new(Asker)).unwrap();
        let mut svc = MemoryServices::default();
        sh.set_evaluator(evaluator(), &mut svc);
        assert!(sh.show_app(AppId("user/asker"), Side::Right, &mut svc));
        (sh, svc)
    }

    fn evaluator() -> Evaluator {
        Evaluator::new(crate::Gc::new(|| false), crate::Gc::new(|| {}))
    }

    #[test]
    fn the_session_is_saved_with_the_calculator_and_comes_back() {
        let (mut sh, mut svc) = asker();
        let calc = AppId::CALCULATOR.as_str();
        EV.with_borrow_mut(|e| {
            e.asks = alloc::vec![ask(1, "(defn sq [x] (* x x))"), ask(2, "(sq 6)")]
        });
        sh.tick(&mut svc);
        sh.tick(&mut svc);
        assert_eq!(svc.store_get(calc, SESSION_KEY), None);
        sh.power_off(&mut svc);
        assert!(svc.store_get(calc, SESSION_KEY).is_some(), "off saves it");
        // Nothing new: not written again; and a save of the Calculator takes it along.
        svc.store.clear();
        sh.flush(&mut svc);
        assert!(svc.store.is_empty());
        sh.person.as_ref().unwrap().dirty.set(true);
        let put = StoreWrite {
            key: "calc/save".into(),
            value: Some(alloc::vec![1]),
        };
        let mut one = alloc::vec![Ok(put)].into_iter();
        sh.with_session(&mut svc)
            .store_commit(calc, &mut one)
            .unwrap();
        assert_eq!(svc.store.len(), 2);
        // With no room for the session the Calculator's own write goes, and the session waits.
        sh.person.as_ref().unwrap().dirty.set(true);
        svc.store.clear();
        {
            let p = sh.person.clone().unwrap();
            let _held = p.eval.borrow_mut();
            let put = StoreWrite {
                key: "calc/save".into(),
                value: Some(alloc::vec![2]),
            };
            let mut one = alloc::vec![Ok(put)].into_iter();
            sh.with_session(&mut svc)
                .store_commit(calc, &mut one)
                .unwrap();
            assert_eq!(svc.store.len(), 1);
            assert!(p.dirty.get());
        }
        // Another app's save has none, and a refused one leaves it for the next.
        sh.person.as_ref().unwrap().dirty.set(true);
        svc.store.remove(&(calc.into(), SESSION_KEY.into()));
        sh.with_session(&mut svc)
            .store_commit("user/asker", &mut core::iter::empty())
            .unwrap();
        svc.refuse = Some(SaveError::NoSpace);
        sh.flush(&mut svc);
        sh.step_notices(svc.now);
        assert!(sh.notice.is_none() || sh.off);
        svc.refuse = None;
        assert_eq!(svc.store_get(calc, SESSION_KEY), None);
        sh.flush(&mut svc);
        // A new device reads it.
        let mut again = std_shell();
        again.set_evaluator(evaluator(), &mut svc);
        let e = again.evaluator().unwrap();
        assert_eq!(e.ans(), Some("36"));
        assert_eq!(crate::rep("(sq 5)", e.env()).unwrap(), "25");
    }

    #[test]
    fn the_first_start_takes_the_rust_calculators_snapshot() {
        let mut svc = MemoryServices::default();
        svc.saved = Some(b"calc-snapshot 1\nans i:7\nend\n".to_vec());
        let mut sh = std_shell();
        sh.set_evaluator(evaluator(), &mut svc);
        assert_eq!(sh.evaluator().unwrap().ans(), Some("7"));
        sh.flush(&mut svc);
        assert!(svc.store_get("system/calculator", SESSION_KEY).is_some());
        assert!(svc.saved.is_some(), "the old one stays");
    }

    fn got() -> Vec<String> {
        EV.with_borrow_mut(|e| core::mem::take(&mut e.got))
    }

    fn ask(id: i64, src: &str) -> EvalRequest {
        EvalRequest::Start {
            id,
            src: src.into(),
            bind: true,
        }
    }

    #[test]
    fn evaluations_run_one_a_tick_and_a_cancel_takes_one_out() {
        let (mut sh, mut svc) = asker();
        assert_eq!(got(), ["vars None Some(false)", "resume"]);
        EV.with_borrow_mut(|e| {
            e.asks = alloc::vec![
                ask(1, "(+ 1 2)"),
                ask(2, "(* ans 2)"),
                ask(3, "(m+ 5)"),
                EvalRequest::Cancel { id: 2 },
                EvalRequest::Cancel { id: 9 },
            ]
        });
        sh.tick(&mut svc);
        assert_eq!(
            got(),
            [
                "vars None Some(false)",
                "2=cancelled",
                "vars Some(\"3\") Some(false)",
                "1=3"
            ]
        );
        assert_eq!(sh.app_next_wake_ms(svc.now), Some(svc.now), "one waits");
        sh.tick(&mut svc);
        assert_eq!(got(), ["vars Some(\"5\") Some(true)", "3=5"]);
        sh.tick(&mut svc);
        assert!(got().is_empty());
    }

    #[test]
    fn leaving_the_app_cancels_what_waits_and_the_evaluator_stays() {
        let (mut sh, mut svc) = asker();
        EV.with_borrow_mut(|e| e.asks = alloc::vec![ask(1, "(def q 4)"), ask(2, "(+ 1 1)")]);
        sh.input(Input::Key(Key::Digit(1)), &mut svc); // a key runs the first at once
        got();
        run(&mut sh, &mut svc, "LONG");
        assert_eq!(got()[1..], ["2=cancelled", "suspend"]);
        EV.with_borrow_mut(|e| e.asks = alloc::vec![ask(3, "(+ q 1)")]);
        sh.tick(&mut svc);
        assert!(got().is_empty(), "not while the menu is open");
        run(&mut sh, &mut svc, "LONG");
        sh.tick(&mut svc);
        assert_eq!(got().last().unwrap(), "3=5");
    }

    #[test]
    fn a_refused_save_shows_at_once_then_at_most_once_a_minute() {
        let (mut sh, mut svc) = asker();
        let text = |sh: &Shell| {
            sh.status()
                .save_notice
                .map(|n| n.chars().iter().collect::<String>())
        };
        let refuse = |n| EV.with_borrow_mut(|e| e.refused = n);
        refuse(1);
        sh.tick(&mut svc);
        assert_eq!(text(&sh).as_deref(), Some("Not saved"));
        svc.tick(SAVE_NOTICE_MS);
        sh.tick(&mut svc);
        assert_eq!(text(&sh), None);
        for _ in 0..2 {
            refuse(1);
            sh.tick(&mut svc);
        }
        assert_eq!(text(&sh), None, "held");
        // Not while off.
        sh.power_off(&mut svc);
        svc.tick(SAVE_NOTICE_EVERY_MS);
        sh.tick(&mut svc);
        assert_eq!(text(&sh), None);
        run(&mut sh, &mut svc, "5");
        sh.tick(&mut svc);
        assert_eq!(text(&sh).as_deref(), Some("Not saved (2)"));
        // An app that goes tries once more, and what is lost is said at once.
        EV.with_borrow_mut(|e| e.refuse = true);
        sh.evict_resident(&mut svc);
        svc.tick(SAVE_NOTICE_MS);
        sh.tick(&mut svc);
        assert_eq!(text(&sh).as_deref(), Some("Lost: Asker"));
    }

    #[derive(Default)]
    struct Fails {
        made: u32,
        resumed: u32,
        dead: bool,
        refuse: bool,
    }

    std::thread_local! {
        static FAILS: core::cell::RefCell<Fails> = core::cell::RefCell::default();
    }

    struct FailCalc;
    impl App for FailCalc {
        fn id(&self) -> AppId {
            AppId::CALCULATOR
        }
        fn name(&self) -> &str {
            "Calculator"
        }
        fn wheel_use(&self) -> WheelUse {
            WheelUse::default()
        }
        fn on_wheel(&mut self, _: Wheel, _: Side, _: &mut dyn Services) {}
        fn on_key(&mut self, i: Input, _: &mut dyn Services) {
            if i == Input::Key(Key::Digit(9)) {
                FAILS.with_borrow_mut(|f| f.dead = true);
            }
        }
        fn tick(&mut self, _: &mut dyn Services) {}
        fn on_resume(&mut self, _: &mut dyn Services) {
            FAILS.with_borrow_mut(|f| f.resumed += 1);
        }
        fn view(&self) -> AppView<'_> {
            AppView::Draw(&[])
        }
        fn failed(&self) -> bool {
            FAILS.with_borrow(|f| f.dead)
        }
        fn take_refused(&mut self) -> Option<(Vec<String>, SaveError)> {
            FAILS.with_borrow_mut(|f| {
                core::mem::take(&mut f.refuse).then(|| (Vec::new(), SaveError::Failed))
            })
        }
    }

    fn make_fail() -> Box<dyn App> {
        FAILS.with_borrow_mut(|f| {
            f.made += 1;
            f.dead = false;
        });
        Box::new(FailCalc)
    }

    #[test]
    fn a_calculator_that_fails_is_loaded_again_once() {
        FAILS.with_borrow_mut(|f| *f = Fails::default());
        let mut sh = Shell::new(
            Box::new(FailCalc),
            alloc::vec![make::<AboutS> as AppFactory],
        )
        .unwrap();
        let mut svc = MemoryServices::default();
        let made = || FAILS.with_borrow(|f| (f.made, f.resumed));
        run(&mut sh, &mut svc, "9");
        assert_eq!(made(), (0, 0), "no factory: it stays");
        FAILS.with_borrow_mut(|f| f.dead = false);
        sh.set_calculator_factory(make_fail);
        FAILS.with_borrow_mut(|f| f.refuse = true);
        run(&mut sh, &mut svc, "9");
        assert_eq!(made(), (1, 1), "made again and in front, in the same call");
        sh.tick(&mut svc);
        assert!(
            sh.status().save_notice.is_some(),
            "its refused writes are told"
        );
        run(&mut sh, &mut svc, "9 9");
        sh.tick(&mut svc);
        assert_eq!(made(), (1, 1), "the second time it keeps its error screen");
        // Leave and come back: a new one, which may fail once more.
        run(&mut sh, &mut svc, "LONG TURN-1 CLICK C");
        assert_eq!(made(), (2, 2));
        run(&mut sh, &mut svc, "9");
        assert_eq!(made(), (3, 3));
        // Behind the menu it is made, and resumed when it comes to the front; not while off.
        run(&mut sh, &mut svc, "LONG TURN-1 CLICK C");
        assert_eq!(made(), (4, 4));
        run(&mut sh, &mut svc, "LONG");
        FAILS.with_borrow_mut(|f| f.dead = true);
        sh.tick(&mut svc);
        assert_eq!(made(), (5, 4));
        run(&mut sh, &mut svc, "LONG");
        assert_eq!(made(), (5, 5));
        run(&mut sh, &mut svc, "LONG TURN-1 CLICK C");
        sh.power_off(&mut svc);
        FAILS.with_borrow_mut(|f| f.dead = true);
        sh.tick(&mut svc);
        assert_eq!(made(), (6, 6));
        run(&mut sh, &mut svc, "5");
        assert_eq!(made(), (7, 7), "at the wake");
    }

    // ---- power, auto-off and unload are the shell's (CLC1-T7) ----

    #[test]
    fn a_held_c_turns_off_and_a_chord_does_not() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "1 2");
        sh.input(Input::KeyDown(Key::C), &mut svc);
        sh.input(Input::KeyDown(Key::C), &mut svc); // a repeat
        svc.tick(HOLD_OFF_MS - 1);
        sh.tick(&mut svc);
        assert!(!sh.is_off());
        svc.tick(1);
        sh.tick(&mut svc);
        assert!(sh.is_off());
        assert!(sh.editor().is_off(), "the editor too, while it is there");
        sh.input(Input::KeyUp(Key::C), &mut svc);
        assert!(sh.is_off(), "the release does nothing");
        // C wakes, and is used up, also when it is held on.
        sh.input(Input::KeyDown(Key::C), &mut svc);
        assert!(!sh.is_off());
        svc.tick(HOLD_OFF_MS * 2);
        sh.tick(&mut svc);
        assert!(!sh.is_off());
        sh.input(Input::KeyUp(Key::C), &mut svc);
        assert_eq!(entry(&sh), "12");
        // C down and another key, or a turn: the C acts first, and no hold is left.
        for other in [Input::Key(Key::Digit(7)), Input::Encoder(EncoderEvent::Ccw)] {
            sh.input(Input::KeyDown(Key::C), &mut svc);
            sh.input(other, &mut svc);
            assert!(!entry(&sh).contains("12"), "{other:?}");
            svc.tick(HOLD_OFF_MS);
            sh.tick(&mut svc);
            assert!(!sh.is_off(), "{other:?}");
            sh.input(Input::KeyUp(Key::C), &mut svc);
            run(&mut sh, &mut svc, "SHIFT C 1 2");
        }
    }

    #[test]
    fn an_unloadable_calculator_goes_when_an_app_opens_and_comes_back() {
        fn calc() -> Box<dyn App> {
            Box::new(Calculator::new(Editor::new()))
        }
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        let mut to = |sh: &mut Shell, svc: &mut MemoryServices| {
            run(sh, svc, "LONG TURN-2 CLICK");
            assert_eq!(sh.current_id(), AppId::ABOUT);
        };
        to(&mut sh, &mut svc);
        assert!(sh.apps[0].app.is_some(), "without a factory it stays");
        run(&mut sh, &mut svc, "C");
        sh.set_calculator_factory(calc);
        run(&mut sh, &mut svc, "LONG");
        assert!(sh.apps[0].app.is_some(), "the menu does not unload it");
        run(&mut sh, &mut svc, "LONG");
        to(&mut sh, &mut svc);
        assert!(sh.apps[0].app.is_none());
        // Everything of the shell works without it.
        assert_eq!(sh.calculator_view(), None);
        sh.flush(&mut svc);
        let _ = sh.view();
        frames(&mut sh, &mut svc, 3);
        press(
            &mut sh,
            &mut svc,
            &[(Key::Shift, true), (ZERO, true), (ZERO, false)],
        );
        press(&mut sh, &mut svc, &[(Key::Shift, false)]);
        sh.set_auto_off_ms(1000);
        svc.tick(1000);
        sh.tick(&mut svc);
        assert!(sh.is_off());
        let _ = sh.view();
        run(&mut sh, &mut svc, "5");
        assert!(!sh.is_off());
        run(&mut sh, &mut svc, "LONG");
        let _ = sh.view();
        run(&mut sh, &mut svc, "LONG C");
        assert_eq!(sh.current_id(), AppId::CALCULATOR);
        run(&mut sh, &mut svc, "7");
        assert_eq!(sh.calculator_view().unwrap().buffer, "7");
        // And when the app in front is ended by an installer, also behind an open menu.
        to(&mut sh, &mut svc);
        sh.evict_resident(&mut svc);
        assert!(sh.apps[0].app.is_some());
        to(&mut sh, &mut svc);
        run(&mut sh, &mut svc, "LONG");
        sh.evict_resident(&mut svc);
        let _ = sh.view();
        run(&mut sh, &mut svc, "LONG 8");
        assert_eq!(sh.current_id(), AppId::CALCULATOR);
    }

    // ---- the link goes to the front app while it is awake (CADR-0182) ----

    std::thread_local! {
        static HAS_LINK: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
    }

    struct LinkSpy;
    impl App for LinkSpy {
        fn id(&self) -> AppId {
            AppId::CALCULATOR
        }
        fn name(&self) -> &str {
            "Calculator"
        }
        fn wheel_use(&self) -> WheelUse {
            WheelUse::default()
        }
        fn on_wheel(&mut self, _: Wheel, _: Side, _: &mut dyn Services) {}
        fn on_key(&mut self, _: Input, _: &mut dyn Services) {}
        fn tick(&mut self, _: &mut dyn Services) {}
        fn view(&self) -> AppView<'_> {
            AppView::Draw(&[])
        }
        fn set_link(&mut self, link: Option<crate::link::Link>) {
            HAS_LINK.set(link.is_some());
        }
    }

    #[test]
    fn the_front_app_has_the_link_only_while_awake_and_in_front() {
        HAS_LINK.set(false);
        let mut sh =
            Shell::new(Box::new(LinkSpy), alloc::vec![make::<AboutS> as AppFactory]).unwrap();
        let mut svc = MemoryServices::default();
        sh.set_link(Some(crate::link::Link::new(crate::link::Role::A)));
        assert!(HAS_LINK.get());
        run(&mut sh, &mut svc, "LONG");
        assert!(!HAS_LINK.get(), "the menu takes it");
        run(&mut sh, &mut svc, "LONG");
        assert!(HAS_LINK.get(), "back in front");
        sh.power_off(&mut svc);
        assert!(!HAS_LINK.get(), "sleep takes it");
        run(&mut sh, &mut svc, "5");
        assert!(HAS_LINK.get(), "the wake gives it back");
        sh.set_link(None);
        assert!(!HAS_LINK.get());
    }

    // ---- the pins go back to rest (CADR-0137) ----

    #[test]
    fn the_pins_are_reset_at_boot_leaving_failing_and_sleep() {
        use crate::services::IoCall;
        let resets =
            |svc: &MemoryServices| svc.io_log.iter().filter(|c| **c == IoCall::Reset).count();
        let mut svc = MemoryServices::default();
        let mut sh = Shell::standard(Editor::new());
        sh.boot(&mut svc);
        assert_eq!(resets(&svc), 1, "at boot");
        run(&mut sh, &mut svc, "LONG TURN-1 CLICK");
        assert_eq!(sh.current_id(), AppId::PREFERENCES);
        let before = resets(&svc);
        run(&mut sh, &mut svc, "LONG");
        assert!(resets(&svc) > before, "the front app leaves");
        let before = resets(&svc);
        sh.power_off(&mut svc);
        assert_eq!(resets(&svc), before + 1, "before sleep");
    }

    #[test]
    fn a_failed_front_app_resets_the_pins_once() {
        use crate::services::IoCall;
        FAILS.with_borrow_mut(|f| *f = Fails::default());
        let mut sh = Shell::new(
            Box::new(FailCalc),
            alloc::vec![make::<AboutS> as AppFactory],
        )
        .unwrap();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "9");
        let resets = svc.io_log.iter().filter(|c| **c == IoCall::Reset).count();
        assert_eq!(resets, 1);
        run(&mut sh, &mut svc, "5 5");
        sh.tick(&mut svc);
        let again = svc.io_log.iter().filter(|c| **c == IoCall::Reset).count();
        assert_eq!(again, 1, "once per failure");
    }

    // ---- the theme ----

    #[test]
    fn the_theme_is_kept_from_preferences_and_read_at_boot() {
        let mut svc = MemoryServices::default();
        let mut sh = Shell::standard(Editor::new());
        assert!(!sh.status().dark);
        run(&mut sh, &mut svc, "LONG TURN-1 CLICK");
        assert_eq!(sh.current_id(), AppId::PREFERENCES);
        sh.tick(&mut svc);
        for _ in 0..crate::prefs::THEME {
            run(&mut sh, &mut svc, "TURN-1");
        }
        run(&mut sh, &mut svc, "CLICK TURN-1");
        assert!(!sh.status().dark, "not before it is chosen");
        run(&mut sh, &mut svc, "CLICK");
        assert!(sh.status().dark);
        assert_eq!(svc.prefs.get(PREF_THEME), Some(&1));
        let mut again = Shell::standard(Editor::new());
        again.boot(&mut svc);
        assert!(again.status().dark);
        svc.prefs.insert(PREF_THEME.into(), 9);
        again.boot(&mut svc);
        assert!(!again.status().dark, "an unknown value is light");
    }

    // ---- SHIFT+0 mutes (ASK-0104) ----

    fn sound(svc: &MemoryServices) -> bool {
        crate::prefs::sound_from_pref(svc.prefs.get(PREF_SOUND).copied())
    }

    fn toast(sh: &Shell) -> Option<SoundToast> {
        sh.status().sound_toast
    }

    /// The keypad: a press, and later a release.
    fn press(sh: &mut Shell, svc: &mut MemoryServices, keys: &[(Key, bool)]) {
        for &(k, down) in keys {
            let i = if down { Input::Key(k) } else { Input::KeyUp(k) };
            sh.input(i, svc);
        }
    }

    const ZERO: Key = Key::Digit(0);

    #[test]
    fn shift_0_mutes_in_the_calculator() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "1");
        press(
            &mut sh,
            &mut svc,
            &[(Key::Shift, true), (Key::Shift, false)],
        );
        press(&mut sh, &mut svc, &[(ZERO, true), (ZERO, false)]);
        assert!(!sound(&svc));
        assert_eq!(toast(&sh), Some(SoundToast::Muted));
        assert!(sh.take_sound_cues().is_empty(), "a mute is silent");
        assert_eq!(entry(&sh), "1");
        assert!(!sh.editor().view().shift, "the latch is used up");
        press(&mut sh, &mut svc, &[(ZERO, true), (ZERO, false)]);
        assert_eq!(entry(&sh), "10", "0 is 0 again");
        // Held down, again and again; and back on clicks.
        press(
            &mut sh,
            &mut svc,
            &[(Key::Shift, true), (ZERO, true), (ZERO, false)],
        );
        assert!(sound(&svc));
        assert_eq!(toast(&sh), Some(SoundToast::On));
        assert_eq!(sh.take_sound_cues(), [SoundCue::Click]);
        press(
            &mut sh,
            &mut svc,
            &[(ZERO, true), (ZERO, false), (Key::Shift, false)],
        );
        assert!(!sound(&svc));
        assert_eq!(entry(&sh), "10");
        // The note goes by itself.
        assert!(sh.app_next_wake_ms(svc.now).is_some());
        svc.tick(SOUND_TOAST_MS);
        sh.tick(&mut svc);
        assert_eq!(toast(&sh), None);
    }

    #[test]
    fn shift_0_mutes_in_an_app_and_the_menu_and_the_0_goes_nowhere() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        to_about(&mut sh, &mut svc);
        log().borrow_mut().clear();
        press(
            &mut sh,
            &mut svc,
            &[(Key::Shift, true), (ZERO, true), (ZERO, false)],
        );
        assert!(!sound(&svc));
        let seen = log().borrow().join(" ");
        assert!(!seen.contains("Digit"), "{seen}");
        // Let go of SHIFT, 0 is the app's.
        press(
            &mut sh,
            &mut svc,
            &[(Key::Shift, false), (ZERO, true), (ZERO, false)],
        );
        assert!(!sound(&svc));
        let seen = log().borrow().join(" ");
        assert!(seen.contains("Digit"), "{seen}");
        // Another key ends it: SHIFT 5 0 is not a mute.
        press(
            &mut sh,
            &mut svc,
            &[
                (Key::Shift, true),
                (Key::Digit(5), true),
                (ZERO, true),
                (Key::Shift, false),
            ],
        );
        assert!(!sound(&svc));
        run(&mut sh, &mut svc, "LONG");
        press(&mut sh, &mut svc, &[(Key::Shift, true), (ZERO, true)]);
        assert!(sound(&svc), "in the menu");
    }

    #[test]
    fn a_key_that_wakes_does_not_mute() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        press(&mut sh, &mut svc, &[(Key::Shift, true)]);
        sh.power_off(&mut svc);
        press(&mut sh, &mut svc, &[(ZERO, true)]);
        assert!(sound(&svc));
        assert!(!sh.is_off());
    }

    #[test]
    fn order_without_installed_apps() {
        let sh = std_shell();
        assert_eq!(
            sh.app_ids(),
            [AppId::CALCULATOR, AppId::PREFERENCES, AppId::ABOUT]
        );
    }

    #[test]
    fn order_with_installed_apps_oldest_first() {
        let mut sh = std_shell();
        sh.register(make::<A>).unwrap();
        sh.register(make::<B>).unwrap();
        let ids: Vec<&str> = sh.app_ids().iter().map(|a| a.0).collect();
        assert_eq!(
            ids,
            [
                "system/calculator",
                "user/a",
                "user/b",
                "system/preferences",
                "system/about"
            ]
        );
    }

    #[test]
    fn reserved_and_duplicate_names_are_refused() {
        let mut sh = std_shell();
        // `make::<Prefs>` poses as Preferences, `make::<AboutS>` as About.
        assert_eq!(
            sh.register(make::<AboutS>),
            Err(RegisterError::ReservedName)
        );
        assert_eq!(sh.register(make::<Prefs>), Err(RegisterError::ReservedName));
        sh.register(make::<A>).unwrap();
        assert_eq!(sh.register(make::<A>), Err(RegisterError::Duplicate));
        assert_eq!(sh.app_ids().len(), 4);
    }

    #[test]
    fn new_refuses_a_bad_set() {
        let calc = || Box::new(Calculator::new(Editor::new())) as Box<dyn App>;
        assert_eq!(
            Shell::new(make::<A>(), vec![]).err(),
            Some(NewError::NotCalculator)
        );
        assert_eq!(
            Shell::new(calc(), vec![make::<A>]).err(),
            Some(NewError::BadSystemApp)
        );
        assert_eq!(
            Shell::new(calc(), vec![make::<Prefs>, make::<Prefs>]).err(),
            Some(NewError::Duplicate)
        );
        assert!(Shell::new(calc(), vec![]).is_ok());
    }

    #[test]
    fn register_keeps_current_and_resident_indices() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        to_about(&mut sh, &mut svc);
        sh.register(make::<A>).unwrap();
        assert_eq!(sh.current_id(), AppId::ABOUT);
        assert_eq!(sh.resident_ids(), [AppId::CALCULATOR, AppId::ABOUT]);
    }

    // ---- menu behaviour table (§15.2) ----

    #[test]
    fn long_press_opens_with_focus_on_the_app_you_came_from() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        assert!(!sh.menu_open());
        run(&mut sh, &mut svc, "LONG");
        assert!(sh.menu_open());
        assert_eq!(focus(&sh), 0);
        assert_eq!(names(&sh), ["Calculator", "Preferences", "About"]);
        run(&mut sh, &mut svc, "TURN-2 CLICK LONG");
        assert_eq!(focus(&sh), 2);
        assert_eq!(sh.current_id(), AppId::ABOUT);
        assert!(log().borrow().contains(&"About suspend".to_string()));
    }

    #[test]
    fn turn_moves_one_app_per_detent_toward_the_top_is_up() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG TURN-1");
        assert_eq!(focus(&sh), 1);
        run(&mut sh, &mut svc, "TURN-1");
        assert_eq!(focus(&sh), 2);
        run(&mut sh, &mut svc, "TURN+1");
        assert_eq!(focus(&sh), 1);
        run(&mut sh, &mut svc, "TURN+1");
        assert_eq!(focus(&sh), 0);
        run(&mut sh, &mut svc, "TURN-2");
        assert_eq!(focus(&sh), 2);
    }

    #[test]
    fn bumper_at_both_ends_never_moves_focus_and_sends_nothing() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG");
        log().borrow_mut().clear();
        run(&mut sh, &mut svc, "TURN+1 TURN+5");
        assert_eq!(focus(&sh), 0);
        run(&mut sh, &mut svc, "TURN-9");
        assert_eq!(focus(&sh), 2);
        run(&mut sh, &mut svc, "TURN-3");
        assert_eq!(focus(&sh), 2);
        assert!(sh.menu_open());
        assert!(
            log().borrow().is_empty(),
            "no app saw anything: {:?}",
            log().borrow()
        );
        assert_eq!(entry(&sh), "");
    }

    #[test]
    fn click_launches_the_focused_app() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG TURN-1 CLICK");
        assert!(!sh.menu_open());
        assert_eq!(sh.current_id(), AppId::PREFERENCES);
        assert!(log().borrow().contains(&"Preferences resume".to_string()));
        assert!(!log().borrow().iter().any(|l| l.contains("wheel")));
    }

    #[test]
    fn equals_launches_like_a_click() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG TURN-2 =");
        assert_eq!(sh.current_id(), AppId::ABOUT);
        assert!(!sh.menu_open());
        assert_eq!(entry(&sh), "");
    }

    #[test]
    fn click_on_the_app_you_came_from_resumes_it() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        to_about(&mut sh, &mut svc);
        log().borrow_mut().clear();
        run(&mut sh, &mut svc, "LONG CLICK");
        assert_eq!(sh.current_id(), AppId::ABOUT);
        assert_eq!(*log().borrow(), ["About suspend", "About resume"]);
    }

    #[test]
    fn double_click_in_the_menu_does_nothing() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG TURN-1");
        log().borrow_mut().clear();
        run(&mut sh, &mut svc, "DCLICK");
        assert!(sh.menu_open());
        assert_eq!(focus(&sh), 1);
        assert!(log().borrow().is_empty());
    }

    #[test]
    fn long_press_in_the_menu_returns_to_the_app_you_came_from() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG TURN-2 LONG");
        assert!(!sh.menu_open());
        assert_eq!(sh.current_id(), AppId::CALCULATOR);
    }

    #[test]
    fn c_in_the_menu_goes_to_the_calculator_and_leaves_the_entry_alone() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "1 2 3 LONG TURN-2 CLICK LONG C");
        assert!(!sh.menu_open());
        assert_eq!(sh.current_id(), AppId::CALCULATOR);
        assert_eq!(
            entry(&sh),
            "123",
            "C that closes the menu does not delete a token"
        );
    }

    #[test]
    fn device_path_c_in_the_menu_is_consumed_whole() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "1 2 3 LONG");
        sh.input(Input::KeyDown(Key::C), &mut svc);
        assert!(!sh.menu_open());
        sh.input(Input::KeyUp(Key::C), &mut svc);
        assert_eq!(entry(&sh), "123");
        // The next C is an ordinary C again (the Editor's own press logic: it removes the token).
        sh.input(Input::KeyDown(Key::C), &mut svc);
        sh.input(Input::KeyUp(Key::C), &mut svc);
        assert_eq!(entry(&sh), "");
    }

    #[test]
    fn off_from_the_menu_blanks_the_screen_and_a_key_wakes_into_the_calculator() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "1 2 LONG TURN-1 HOLD-C");
        assert!(sh.editor().is_off());
        assert!(
            !sh.menu_open(),
            "C in the menu switches to the Calculator first"
        );
        match sh.view() {
            ShellView::App {
                view: AppView::Calculator(v),
                ..
            } => assert!(v.off),
            v => panic!("{v:?}"),
        }
        run(&mut sh, &mut svc, "5");
        assert!(!sh.editor().is_off());
        assert!(!sh.menu_open());
        assert_eq!(entry(&sh), "12", "the waking key is consumed");
    }

    #[test]
    fn held_c_in_the_menu_turns_off_after_the_hold_time() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG");
        sh.input(Input::KeyDown(Key::C), &mut svc);
        assert!(!sh.editor().is_off());
        svc.tick(HOLD_OFF_MS);
        sh.tick(&mut svc);
        assert!(sh.editor().is_off());
        sh.input(Input::KeyUp(Key::C), &mut svc);
        assert!(sh.editor().is_off(), "the release does not wake it");
    }

    #[test]
    fn off_works_from_another_app_and_wakes_there() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        to_about(&mut sh, &mut svc);
        run(&mut sh, &mut svc, "HOLD-C");
        assert_eq!(sh.current_id(), AppId::ABOUT);
        assert!(sh.editor().is_off());
        run(&mut sh, &mut svc, "CLICK");
        assert!(!sh.editor().is_off());
        assert_eq!(sh.current_id(), AppId::ABOUT);
        assert!(
            !log().borrow().iter().any(|l| l.contains("wheel")),
            "wake click consumed"
        );
        // Device path: KeyDown, 2 s in About.
        sh.input(Input::KeyDown(Key::C), &mut svc);
        svc.tick(HOLD_OFF_MS);
        sh.tick(&mut svc);
        assert!(sh.editor().is_off());
        assert_eq!(sh.current_id(), AppId::ABOUT);
    }

    #[test]
    fn short_c_below_the_root_is_one_key_on_release() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        to_about(&mut sh, &mut svc);
        AT_ROOT.with(|r| r.set(false));
        log().borrow_mut().clear();
        sh.input(Input::KeyDown(Key::C), &mut svc);
        assert!(log().borrow().is_empty());
        sh.input(Input::KeyUp(Key::C), &mut svc);
        assert_eq!(*log().borrow(), ["About key Key(C)"]);
        assert_eq!(sh.current_id(), AppId::ABOUT);
        AT_ROOT.with(|r| r.set(true));
    }

    #[test]
    fn short_c_at_the_root_returns_to_the_calculator_undelivered() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "1 2");
        to_about(&mut sh, &mut svc);
        log().borrow_mut().clear();
        sh.input(Input::KeyDown(Key::C), &mut svc);
        sh.input(Input::KeyUp(Key::C), &mut svc);
        assert_eq!(sh.current_id(), AppId::CALCULATOR);
        assert_eq!(*log().borrow(), ["About suspend"]);
        assert_eq!(entry(&sh), "12");
        to_about(&mut sh, &mut svc);
        run(&mut sh, &mut svc, "C");
        assert_eq!(sh.current_id(), AppId::CALCULATOR);
    }

    #[test]
    fn auto_off_works_while_in_another_app_and_activity_there_defers_it() {
        // One shared clock for the Editor and the shell (§15.9 rule 9).
        #[derive(Clone, Default)]
        struct Shared(Rc<RefCell<MemoryServices>>);
        impl Services for Shared {
            fn load_state(&mut self) -> Option<Vec<u8>> {
                None
            }
            fn save_state(&mut self, _: &[u8]) {}
            fn now_ms(&mut self) -> u64 {
                self.0.borrow().now
            }
        }
        let clock = Shared::default();
        let mut svc = clock.clone();
        let mut sh = Shell::new(
            Box::new(Calculator::new(Editor::with_services(Box::new(
                clock.clone(),
            )))),
            vec![make::<Prefs>, make::<AboutS>],
        )
        .unwrap();
        sh.set_auto_off_ms(1000);
        run_shared(&mut sh, &mut svc, "LONG TURN-2 CLICK");
        assert_eq!(sh.current_id(), AppId::ABOUT);
        clock.0.borrow_mut().tick(900);
        run_shared(&mut sh, &mut svc, "TURN+1"); // activity in About
        clock.0.borrow_mut().tick(900);
        sh.tick(&mut svc);
        assert!(!sh.editor().is_off());
        clock.0.borrow_mut().tick(200);
        sh.tick(&mut svc);
        assert!(sh.editor().is_off());
        assert_eq!(sh.current_id(), AppId::ABOUT);
    }

    #[test]
    fn the_saved_auto_off_time_applies_at_boot_and_when_chosen() {
        fn real_prefs() -> Box<dyn App> {
            Box::new(crate::prefs::Prefs::new())
        }
        let mut svc = MemoryServices::default();
        let shell = || {
            Shell::new(
                Box::new(Calculator::new(Editor::new())),
                vec![real_prefs as AppFactory],
            )
            .unwrap()
        };
        let mut sh = shell();
        sh.boot(&mut svc);
        assert_eq!(sh.auto_off_ms(), 120_000);
        // Preferences, Auto Off, two rows down: 5 min.
        run(&mut sh, &mut svc, "LONG TURN-1 CLICK TURN-1 CLICK TURN-2");
        assert_eq!(sh.auto_off_ms(), 120_000);
        run(&mut sh, &mut svc, "CLICK");
        assert_eq!(sh.auto_off_ms(), 300_000);
        let mut sh = shell();
        sh.boot(&mut svc);
        assert_eq!(sh.auto_off_ms(), 300_000);
        svc.pref_set(PREF_AUTO_OFF_MS, 0); // never is not offered
        sh.boot(&mut svc);
        assert_eq!(sh.auto_off_ms(), 120_000);
    }

    #[test]
    fn the_text_size_preference_and_a_hosts_choice() {
        fn real_prefs() -> Box<dyn App> {
            Box::new(crate::prefs::Prefs::new())
        }
        let mut svc = MemoryServices::default();
        let mut sh = Shell::new(
            Box::new(Calculator::new(Editor::new())),
            vec![real_prefs as AppFactory],
        )
        .unwrap();
        sh.boot(&mut svc);
        assert_eq!(sh.text_size(), TextSize::Default);
        sh.set_text_size(TextSize::Small); // not saved
        assert_eq!(svc.pref_get(PREF_TEXT_SIZE), None);
        // Keeping a menu line style does not undo the host's choice.
        run(&mut sh, &mut svc, "LONG TURN-1 CLICK CLICK CLICK");
        assert_eq!(sh.status().text_size, TextSize::Small);
        run(&mut sh, &mut svc, "TURN-5 CLICK TURN-3 CLICK");
        assert_eq!(sh.status().text_size, TextSize::Mixed);
        // Keeping the size that is already saved also replaces the host's choice.
        sh.set_text_size(TextSize::Large);
        run(&mut sh, &mut svc, "CLICK CLICK");
        assert_eq!(sh.status().text_size, TextSize::Mixed);
        sh.boot(&mut svc);
        assert_eq!(sh.text_size(), TextSize::Mixed);
    }

    /// Give the shell gestures of either wheel.
    fn two(sh: &mut Shell, svc: &mut MemoryServices, gs: &[(Gesture, Side)]) {
        for (g, side) in gs {
            sh.gesture(*g, *side, svc);
        }
    }

    fn menu_side(sh: &Shell) -> Side {
        match sh.menu_view() {
            ShellView::Menu(m) => m.side,
            _ => unreachable!(),
        }
    }

    /// A shell with app A in front, and nothing logged.
    fn shell_in_a(svc: &mut MemoryServices) -> Shell {
        let mut sh = std_shell();
        sh.register(make::<A>).unwrap();
        run(&mut sh, svc, "LONG TURN-1 CLICK");
        assert_eq!(sh.current_id(), AppId("user/a"));
        frames(&mut sh, svc, 20);
        log().borrow_mut().clear();
        sh
    }

    #[test]
    fn both_wheels_reach_the_app_with_their_side() {
        let mut svc = MemoryServices::default();
        let mut sh = shell_in_a(&mut svc);
        run(&mut sh, &mut svc, "L:TURN+2 R:TURN-1 TURN+1 L:CLICK CLICK");
        assert_eq!(
            *log().borrow(),
            [
                "A wheel Turn(2) left",
                "A wheel Turn(-1)",
                "A wheel Turn(1)",
                "A wheel Click left",
                "A wheel Click"
            ]
        );
    }

    #[test]
    fn the_wheel_that_opens_the_menu_owns_its_layout() {
        use Side::{Left, Right};
        for (tokens, side) in [("L:LONG", Left), ("R:LONG", Right), ("LONG", Right)] {
            let mut svc = MemoryServices::default();
            let mut sh = std_shell();
            run(&mut sh, &mut svc, tokens);
            assert_eq!(menu_side(&sh), side);
            // The other wheel moves the focus; the layout does not jump.
            let other = if side == Left { "R:TURN-1" } else { "L:TURN-1" };
            run(&mut sh, &mut svc, other);
            assert_eq!((focus(&sh), menu_side(&sh)), (1, side));
            // Either wheel launches.
            run(
                &mut sh,
                &mut svc,
                if side == Left { "R:CLICK" } else { "L:CLICK" },
            );
            assert!(!sh.menu_open());
            assert_eq!(sh.current_id(), AppId::PREFERENCES);
            assert_eq!(menu_side(&sh), side, "the closing picture keeps it too");
        }
    }

    #[test]
    fn preferences_take_the_layout_of_the_menu_that_launched_them() {
        fn real_prefs() -> Box<dyn App> {
            Box::new(crate::prefs::Prefs::new())
        }
        let side_of = |sh: &Shell| match sh.app_view() {
            ShellView::App {
                view: AppView::Prefs(p),
                ..
            } => p.side,
            _ => panic!("not Preferences"),
        };
        let calc = || Box::new(Calculator::new(Editor::new()));
        for (launch, side) in [
            ("L:LONG TURN-1 CLICK", Side::Left),
            ("L:LONG TURN-1 =", Side::Left),
            ("R:LONG L:TURN-1 L:CLICK", Side::Right),
        ] {
            let mut svc = MemoryServices::default();
            let mut sh = Shell::new(calc(), vec![real_prefs as AppFactory]).unwrap();
            run(&mut sh, &mut svc, launch);
            assert_eq!(side_of(&sh), side, "{launch}");
            // Opened by the other wheel and closed again: not a launch, so nothing jumps.
            let other = if side == Side::Left { "R:" } else { "L:" };
            run(&mut sh, &mut svc, &format!("{other}LONG {other}LONG"));
            assert_eq!(sh.current_id(), AppId::PREFERENCES);
            assert_eq!(side_of(&sh), side, "{launch}, returned to");
        }
    }

    #[test]
    fn in_the_menu_the_other_rims_press_is_dropped_up_to_its_release() {
        use Gesture::*;
        use Side::{Left, Right};
        let mut svc = MemoryServices::default();
        let mut sh = std_shell();
        // The left rim opens the menu and stays down; the right one is clicked.
        two(&mut sh, &mut svc, &[(PressStart, Left), (LongPress, Left)]);
        assert!(sh.menu_open());
        two(
            &mut sh,
            &mut svc,
            &[(PressStart, Right), (HoldCharge(0), Right)],
        );
        assert_eq!((sh.press_frames, sh.hold_charge), (0, None), "no animation");
        two(&mut sh, &mut svc, &[(PressEnd, Right), (Click, Right)]);
        assert!(sh.menu_open(), "no launch");
        // It turns the menu, and does not count for the rim that is down.
        two(
            &mut sh,
            &mut svc,
            &[
                (Turn(-1), Right),
                (PressEnd, Left),
                (LongPressRelease { turned: 0 }, Left),
            ],
        );
        assert!(sh.menu_open(), "released without turning: browsing");
        assert_eq!(focus(&sh), 1);
        // Pressed under the active rim and let go after it: still dropped, long press too.
        two(
            &mut sh,
            &mut svc,
            &[
                (PressStart, Left),
                (PressStart, Right),
                (PressEnd, Left),
                (LongPress, Right),
                (PressEnd, Right),
                (LongPressRelease { turned: 3 }, Right),
            ],
        );
        assert!(sh.menu_open());
        // The next press of either rim is its own again.
        two(
            &mut sh,
            &mut svc,
            &[(PressStart, Right), (PressEnd, Right), (Click, Right)],
        );
        assert!(!sh.menu_open());
        assert_eq!(sh.current_id(), AppId::PREFERENCES);
    }

    #[test]
    fn only_the_rim_that_opened_the_menu_launches_by_release() {
        use Gesture::*;
        use Side::{Left, Right};
        let mut svc = MemoryServices::default();
        let mut sh = std_shell();
        two(
            &mut sh,
            &mut svc,
            &[
                (PressStart, Right),
                (PressStart, Left), // in the Calculator, before the menu opens
                (LongPress, Right),
                (LongPress, Left),
                (Turn(-1), Left),
                (PressEnd, Left),
                (LongPressRelease { turned: -1 }, Left),
            ],
        );
        assert!(sh.menu_open(), "the left rim neither closes nor launches");
        two(
            &mut sh,
            &mut svc,
            &[
                (Turn(-1), Right),
                (PressEnd, Right),
                (LongPressRelease { turned: -1 }, Right),
            ],
        );
        assert!(!sh.menu_open());
        assert_eq!(sh.current_id(), AppId::ABOUT);
    }

    #[test]
    fn in_an_app_the_other_rims_click_arrives_without_its_long_press_or_animation() {
        use Gesture::*;
        use Side::{Left, Right};
        let mut svc = MemoryServices::default();
        let mut sh = shell_in_a(&mut svc);
        two(
            &mut sh,
            &mut svc,
            &[
                (PressStart, Left),
                (HoldCharge(2), Left),
                (PressStart, Right),
                (PressEnd, Right),
                (Click, Right),
            ],
        );
        assert_eq!(*log().borrow(), ["A wheel Click"]);
        assert_eq!(sh.hold_charge, Some(2), "the active rim's charge goes on");
        assert_ne!(sh.press_frames, 0);
        two(
            &mut sh,
            &mut svc,
            &[
                (PressStart, Right),
                (LongPress, Right),
                (PressEnd, Right),
                (LongPressRelease { turned: 0 }, Right),
            ],
        );
        assert!(!sh.menu_open(), "the other rim's long press opens nothing");
        two(&mut sh, &mut svc, &[(PressEnd, Left), (Click, Left)]);
        assert_eq!((sh.press_frames, sh.hold_charge), (0, None));
        assert_eq!(*log().borrow(), ["A wheel Click", "A wheel Click left"]);
        // Nothing is left active.
        two(
            &mut sh,
            &mut svc,
            &[(PressStart, Right), (LongPress, Right)],
        );
        assert!(sh.menu_open());
        assert_eq!(menu_side(&sh), Right);
    }

    #[test]
    fn a_long_press_that_wakes_the_device_is_the_active_rim() {
        use Gesture::*;
        use Side::{Left, Right};
        let mut svc = MemoryServices::default();
        let mut sh = std_shell();
        run(&mut sh, &mut svc, "L:LONG");
        sh.power_off(&mut svc);
        two(
            &mut sh,
            &mut svc,
            &[(PressStart, Right), (LongPress, Right)],
        );
        assert!(sh.menu_open() && !sh.is_off(), "as it was");
        assert_eq!(menu_side(&sh), Left, "with the layout it had");
        two(
            &mut sh,
            &mut svc,
            &[
                (Turn(-1), Right),
                (PressStart, Left),
                (PressEnd, Left),
                (Click, Left),
            ],
        );
        assert!(sh.menu_open(), "the rim that woke it is still down");
        assert_eq!(focus(&sh), 0, "and its turns are dropped");
        run(&mut sh, &mut svc, "L:TURN-1 R:RELEASE-1");
        assert!(sh.menu_open(), "its release launches nothing");
        assert_eq!(focus(&sh), 1);
        // Pressed while off and let go after: not stuck.
        two(&mut sh, &mut svc, &[(PressStart, Left), (LongPress, Left)]);
        assert!(!sh.menu_open());
        // Off, with both rims down: the other rim's long press wakes, and leaves nothing behind.
        let mut sh = shell_in_a(&mut svc);
        sh.power_off(&mut svc);
        two(
            &mut sh,
            &mut svc,
            &[
                (PressStart, Left),
                (PressStart, Right),
                (LongPress, Right),
                (PressEnd, Left),
                (PressEnd, Right),
                (LongPressRelease { turned: 2 }, Right),
                (Turn(1), Right),
            ],
        );
        assert!(!sh.is_off() && !sh.menu_open());
        assert_eq!(*log().borrow(), ["A wheel Turn(1)"]);
        // The rim that closed the menu is dropped until let go; the other one is not.
        let mut sh = shell_in_a(&mut svc);
        run(&mut sh, &mut svc, "L:LONG L:LONG L:TURN+1 R:TURN+1");
        assert_eq!(log().borrow().last().unwrap(), "A wheel Turn(1)");
    }

    #[test]
    fn idle_returns_to_the_app_you_came_from() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG TURN-1");
        svc.tick(MENU_IDLE_MS - 1);
        sh.tick(&mut svc);
        assert!(sh.menu_open());
        svc.tick(1);
        sh.tick(&mut svc);
        assert!(!sh.menu_open());
        assert_eq!(sh.current_id(), AppId::CALCULATOR);
    }

    #[test]
    fn activity_restarts_the_idle_clock() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG");
        svc.tick(MENU_IDLE_MS - 1);
        run(&mut sh, &mut svc, "TURN-1");
        svc.tick(MENU_IDLE_MS - 1);
        sh.tick(&mut svc);
        assert!(sh.menu_open());
    }

    #[test]
    fn fast_path_launches_the_focused_app_on_release() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG TURN-2 RELEASE-2");
        assert!(!sh.menu_open());
        assert_eq!(sh.current_id(), AppId::ABOUT);
    }

    #[test]
    fn release_without_turning_leaves_the_menu_open() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG RELEASE");
        assert!(sh.menu_open());
    }

    #[test]
    fn after_a_closing_long_press_turns_and_release_are_dropped_until_press_end() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG LONG");
        assert!(!sh.menu_open());
        log().borrow_mut().clear();
        // Held rim, turned, released: nothing happens (Calculator would otherwise see the turn).
        sh.gesture(Gesture::Turn(3), Side::Right, &mut svc);
        sh.gesture(
            Gesture::LongPressRelease { turned: 3 },
            Side::Right,
            &mut svc,
        );
        assert!(!sh.menu_open());
        // PressEnd ends the dropping: a fresh press works.
        sh.gesture(Gesture::PressEnd, Side::Right, &mut svc);
        run(&mut sh, &mut svc, "LONG");
        assert!(sh.menu_open());
        // A turn right after PressEnd (a new hold) is not dropped either.
        run(&mut sh, &mut svc, "LONG");
        sh.gesture(Gesture::PressEnd, Side::Right, &mut svc);
        run(&mut sh, &mut svc, "1 2 TURN+1");
        assert_eq!(sh.editor().view().cursor, 1);
    }

    #[test]
    fn other_keys_do_nothing_in_the_menu() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "1 LONG 2 + DEL");
        assert!(sh.menu_open());
        assert_eq!(entry(&sh), "1");
        assert!(log().borrow().is_empty());
    }

    // ---- suspend / resume, resident policy ----

    #[test]
    fn suspend_before_leaving_and_resume_on_entering() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG TURN-1 CLICK");
        log().borrow_mut().clear();
        run(&mut sh, &mut svc, "LONG TURN+1 CLICK");
        assert_eq!(*log().borrow(), ["Preferences suspend"]);
    }

    #[test]
    fn resident_policy_calculator_plus_one_and_relaunch_after_eviction() {
        let mut sh = std_shell();
        sh.register(make::<A>).unwrap();
        let mut svc = MemoryServices::default();
        log().borrow_mut().clear();
        assert_eq!(sh.resident_ids(), [AppId::CALCULATOR]);
        run(&mut sh, &mut svc, "LONG TURN-1 CLICK"); // Calculator -> A
        assert_eq!(sh.resident_ids(), [AppId::CALCULATOR, AppId("user/a")]);
        assert_eq!(*log().borrow(), ["A new", "A resume"]);
        // A -> About: A is ended (it was suspended when the menu opened).
        log().borrow_mut().clear();
        run(&mut sh, &mut svc, "LONG TURN-2 CLICK");
        assert_eq!(sh.resident_ids(), [AppId::CALCULATOR, AppId::ABOUT]);
        assert_eq!(*log().borrow(), ["A suspend", "About new", "About resume"]);
        // Back to the Calculator keeps About resident.
        run(&mut sh, &mut svc, "LONG TURN+5 CLICK");
        assert_eq!(sh.resident_ids(), [AppId::CALCULATOR, AppId::ABOUT]);
        // A can be launched again: a fresh one is built, About is ended.
        log().borrow_mut().clear();
        run(&mut sh, &mut svc, "LONG TURN-1 CLICK");
        assert_eq!(sh.resident_ids(), [AppId::CALCULATOR, AppId("user/a")]);
        assert_eq!(*log().borrow(), ["A new", "A resume"]);
    }

    #[test]
    fn unregister_removes_an_installed_app_even_in_front() {
        let mut sh = std_shell();
        sh.register(make::<A>).unwrap();
        sh.register(make::<B>).unwrap();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG TURN-2 CLICK"); // Calculator -> B
        assert_eq!(sh.current_id(), AppId("user/b"));
        log().borrow_mut().clear();
        assert!(sh.unregister(AppId("user/b"), &mut svc));
        // The Calculator takes its place; B's state is dropped with no suspend.
        assert_eq!(sh.current_id(), AppId::CALCULATOR);
        assert_eq!(sh.resident_ids(), [AppId::CALCULATOR]);
        assert!(!log().borrow().iter().any(|l| l == "B suspend"));
        let ids: Vec<&str> = sh.app_ids().iter().map(|a| a.0).collect();
        assert_eq!(
            ids,
            [
                "system/calculator",
                "user/a",
                "system/preferences",
                "system/about"
            ]
        );
        // The menu still works, and A can be removed and registered again.
        run(&mut sh, &mut svc, "LONG TURN-1 CLICK");
        assert_eq!(sh.current_id(), AppId("user/a"));
        assert!(sh.unregister(AppId("user/a"), &mut svc));
        sh.register(make::<A>).unwrap();
        // System apps and unknown ids are not removed.
        assert!(!sh.unregister(AppId::ABOUT, &mut svc));
        assert!(!sh.unregister(AppId::CALCULATOR, &mut svc));
        assert!(!sh.unregister(AppId("user/none"), &mut svc));
    }

    // ---- gesture routing ----

    #[test]
    fn wheel_goes_to_the_foreground_app_per_wheel_use() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG TURN-1 CLICK");
        log().borrow_mut().clear();
        run(&mut sh, &mut svc, "TURN+3 CLICK DCLICK"); // Probe does not declare double click
        assert_eq!(
            *log().borrow(),
            ["Preferences wheel Turn(3)", "Preferences wheel Click"]
        );
        assert!(!sh.uses_double_click());
    }

    /// WS-PL-25: an app that gave way to the Calculator leaves no menu in the fade.
    #[test]
    fn the_fade_from_an_app_that_gave_way_starts_blank() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        to_about(&mut sh, &mut svc);
        let about = sh.current;
        run(&mut sh, &mut svc, "C");
        sh.evict(about, &mut svc);
        sh.resident_other = None;
        let ShellView::Transition { from, to, .. } = sh.view() else {
            panic!("no fade");
        };
        assert!(matches!(
            *from,
            ShellView::App {
                view: AppView::Draw([]),
                ..
            }
        ));
        assert!(matches!(
            *to,
            ShellView::App {
                view: AppView::Calculator(_),
                ..
            }
        ));
    }

    #[test]
    fn uses_double_click_follows_the_foreground_app() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        assert!(sh.uses_double_click(), "Calculator");
        run(&mut sh, &mut svc, "LONG");
        assert!(!sh.uses_double_click(), "never in the menu");
        run(&mut sh, &mut svc, "TURN-1 CLICK");
        assert!(!sh.uses_double_click(), "Preferences");
    }

    #[test]
    fn keys_reach_a_non_calculator_app_raw() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        to_about(&mut sh, &mut svc);
        log().borrow_mut().clear();
        run(&mut sh, &mut svc, "7");
        assert_eq!(*log().borrow(), ["About key Key(Digit(7))"]);
    }

    #[test]
    fn signals_never_reach_an_app_and_set_the_view() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        sh.gesture(Gesture::PressStart, Side::Right, &mut svc);
        sh.gesture(Gesture::HoldCharge(3), Side::Right, &mut svc);
        match sh.view() {
            ShellView::App { hold_charge, .. } => assert_eq!(hold_charge, Some(3)),
            v => panic!("{v:?}"),
        }
        sh.gesture(Gesture::PressCancel, Side::Right, &mut svc);
        match sh.view() {
            ShellView::App {
                hold_charge,
                press_sink,
                ..
            } => {
                assert_eq!((hold_charge, press_sink), (None, 0))
            }
            v => panic!("{v:?}"),
        }
        sh.gesture(Gesture::HoldCharge(4), Side::Right, &mut svc);
        sh.gesture(Gesture::PressEnd, Side::Right, &mut svc);
        match sh.view() {
            ShellView::App { hold_charge, .. } => assert_eq!(hold_charge, None),
            v => panic!("{v:?}"),
        }
        assert!(log().borrow().is_empty());
    }

    // ---- view and frame clock ----

    #[test]
    fn view_is_a_transition_for_a_few_frames_then_settles() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG");
        assert!(matches!(
            sh.view(),
            ShellView::Transition {
                kind: TransitionKind::Open,
                frame: 0,
                ..
            }
        ));
        frames(&mut sh, &mut svc, 8);
        assert!(matches!(sh.view(), ShellView::Menu(_)));
        run(&mut sh, &mut svc, "CLICK");
        assert!(matches!(
            sh.view(),
            ShellView::Transition {
                kind: TransitionKind::Launch,
                ..
            }
        ));
        frames(&mut sh, &mut svc, 8);
        assert!(matches!(sh.view(), ShellView::App { .. }));
    }

    #[test]
    fn menu_view_lists_names_and_focus_and_line_style() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        svc.pref_set(PREF_MENU_LINE_STYLE, LineStyle::Wavy.index());
        run(&mut sh, &mut svc, "LONG");
        frames(&mut sh, &mut svc, 8);
        run(&mut sh, &mut svc, "TURN-1");
        match sh.view() {
            ShellView::Menu(m) => {
                assert_eq!(m.items, ["Calculator", "Preferences", "About"]);
                assert_eq!(m.focus, 1);
                assert_eq!(m.line_style, LineStyle::Wavy);
            }
            v => panic!("{v:?}"),
        }
    }

    // ---- the Calculator: A7 remap and an untouched state ----

    #[test]
    fn a7_click_is_the_old_press_and_double_click_cycles_the_view() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "1 2 3 CLICK 9");
        assert_eq!(entry(&sh), "9123", "click jumps to the start");
        run(&mut sh, &mut svc, "CLICK 4");
        assert_eq!(entry(&sh), "91234", "click again jumps to the end");
        run(&mut sh, &mut svc, "AC ( / SPC 1 SPC 3 = DCLICK");
        assert_eq!(sh.editor().view().view_mode, crate::ViewMode::Decimal);
        run(&mut sh, &mut svc, "SHIFT =");
        assert_eq!(sh.editor().view().view_mode, crate::ViewMode::Scientific);
    }

    #[test]
    fn a7_click_recalls_history_and_turn_is_as_today() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "( + 1 SPC 2 = AC CCW CLICK");
        assert_eq!(entry(&sh), "(+ 1 2)");
        run(&mut sh, &mut svc, "TURN+1 5");
        assert_eq!(entry(&sh), "(+ 1 25)");
    }

    #[test]
    fn click_on_a_long_result_recalls_instead_of_cycling() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(
            &mut sh,
            &mut svc,
            "( \u{D7} 99999999999 SPC 99999999999 SPC 99999999999 =",
        );
        let mode = sh.editor().view().view_mode;
        run(&mut sh, &mut svc, "CLICK");
        assert_eq!(sh.editor().view().view_mode, mode);
        assert!(entry(&sh).starts_with("(*"), "{}", entry(&sh));
    }

    #[test]
    fn legacy_pins_map_to_wheel_gestures() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "1 2 3 CCW2 CW PRESS 9");
        assert_eq!(entry(&sh), "1239");
    }

    #[test]
    fn calculator_state_survives_menu_round_trips() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "( + 1 SPC 2 = M+ ( * 3 SPC 4 = 7 CCW");
        let snap = |sh: &Shell| {
            let v = sh.editor().view();
            (
                v.buffer.to_string(),
                v.cursor,
                v.ans.map(|s| s.to_string()),
                v.history.len(),
                v.memory_nonzero,
            )
        };
        let before = snap(&sh);
        for script in [
            "LONG LONG RELEASE",
            "LONG TURN-1 TURN+1 CLICK",
            "LONG TURN-2 CLICK LONG TURN+2 CLICK",
            "LONG DCLICK TURN+5 TURN-5 LONG RELEASE",
            "LONG C",
            "LONG TURN-2 RELEASE-2 LONG TURN+2 RELEASE+2",
            "LONG =",
        ] {
            run(&mut sh, &mut svc, script);
            assert!(!sh.menu_open(), "{script}");
            assert_eq!(snap(&sh), before, "{script}");
        }
    }

    #[test]
    fn long_press_wakes_an_off_device_instead_of_opening_the_menu() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "HOLD-C");
        assert!(sh.editor().is_off());
        run(&mut sh, &mut svc, "LONG");
        assert!(!sh.editor().is_off());
        assert!(!sh.menu_open());
    }

    // ---- review fixes ----

    #[test]
    fn a_short_c_in_the_menu_never_powers_off_later() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "5 LONG");
        sh.input(Input::KeyDown(Key::C), &mut svc);
        sh.input(Input::KeyUp(Key::C), &mut svc);
        svc.tick(HOLD_OFF_MS * 3);
        sh.tick(&mut svc);
        assert!(!sh.editor().is_off());
        assert_eq!(entry(&sh), "5");
        // And the next short C is an ordinary C (no stale swallow).
        sh.input(Input::KeyDown(Key::C), &mut svc);
        sh.input(Input::KeyUp(Key::C), &mut svc);
        assert_eq!(entry(&sh), "");
    }

    #[test]
    fn a_short_c_at_an_app_root_leaves_no_stale_state() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "5");
        to_about(&mut sh, &mut svc);
        sh.input(Input::KeyDown(Key::C), &mut svc);
        sh.input(Input::KeyUp(Key::C), &mut svc);
        assert_eq!(sh.current_id(), AppId::CALCULATOR);
        svc.tick(HOLD_OFF_MS * 3);
        sh.tick(&mut svc);
        assert!(!sh.editor().is_off());
        // The next short C in the Calculator reaches the Editor.
        sh.input(Input::KeyDown(Key::C), &mut svc);
        sh.input(Input::KeyUp(Key::C), &mut svc);
        assert_eq!(entry(&sh), "");
        // A short C in another app after that still returns (nothing swallowed it).
        to_about(&mut sh, &mut svc);
        sh.input(Input::KeyDown(Key::C), &mut svc);
        sh.input(Input::KeyUp(Key::C), &mut svc);
        assert_eq!(sh.current_id(), AppId::CALCULATOR);
    }

    #[test]
    fn a_c_held_in_the_calculator_when_the_menu_opens_never_powers_off() {
        #[derive(Clone, Default)]
        struct Shared(Rc<RefCell<MemoryServices>>);
        impl Services for Shared {
            fn load_state(&mut self) -> Option<Vec<u8>> {
                None
            }
            fn save_state(&mut self, _: &[u8]) {}
            fn now_ms(&mut self) -> u64 {
                self.0.borrow().now
            }
        }
        let clock = Shared::default();
        let mut svc = clock.clone();
        let mut sh = Shell::standard(Editor::with_services(Box::new(clock.clone())));
        run_shared(&mut sh, &mut svc, "5");
        sh.input(Input::KeyDown(Key::C), &mut svc);
        run_shared(&mut sh, &mut svc, "LONG");
        sh.input(Input::KeyUp(Key::C), &mut svc);
        run_shared(&mut sh, &mut svc, "LONG");
        clock.0.borrow_mut().tick(3000);
        sh.tick(&mut svc);
        assert!(!sh.editor().is_off());
        assert_eq!(entry(&sh), "5", "the used-up C did not delete either");
    }

    #[test]
    fn a_long_press_that_wakes_drops_its_turns_and_release() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "1 2 3 HOLD-C LONG TURN-2");
        assert!(!sh.editor().is_off());
        assert_eq!(
            sh.editor().view().cursor,
            3,
            "the turn did not move the cursor"
        );
        run(&mut sh, &mut svc, "RELEASE-2");
        assert!(!sh.menu_open());
        run(&mut sh, &mut svc, "TURN+1");
        assert_eq!(
            sh.editor().view().cursor,
            2,
            "after PressEnd turns work again"
        );
    }

    #[test]
    fn c_at_a_root_transitions_from_the_app_not_the_menu() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        to_about(&mut sh, &mut svc);
        frames(&mut sh, &mut svc, 8);
        run(&mut sh, &mut svc, "C");
        match sh.view() {
            ShellView::Transition {
                kind: TransitionKind::Return,
                from,
                ..
            } => {
                assert!(matches!(
                    *from,
                    ShellView::App {
                        view: AppView::About(_),
                        ..
                    }
                ));
            }
            v => panic!("{v:?}"),
        }
    }

    #[test]
    fn bumper_and_list_move_as_one_body() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG TURN+1");
        let motion = |sh: &Shell| match sh.view() {
            ShellView::Transition { to, .. } => match *to {
                ShellView::Menu(m) => m.motion,
                v => panic!("{v:?}"),
            },
            ShellView::Menu(m) => m.motion,
            v => panic!("{v:?}"),
        };
        frames(&mut sh, &mut svc, 2);
        let m = motion(&sh);
        assert!(matches!(m.bumper, Some((End::Top, p)) if p > 0), "{m:?}");
        assert!(m.list_dy > 0, "the list is pushed down at the top bumper");
        // Bottom end.
        run(&mut sh, &mut svc, "TURN-9");
        frames(&mut sh, &mut svc, 8);
        run(&mut sh, &mut svc, "TURN-1");
        frames(&mut sh, &mut svc, 2);
        let m = motion(&sh);
        assert!(matches!(m.bumper, Some((End::Bottom, p)) if p > 0), "{m:?}");
        assert!(m.list_dy < 0, "the list is pushed up at the bottom bumper");
    }

    #[test]
    fn launch_holds_until_the_needle_lands() {
        let mut sh = std_shell();
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG TURN-1");
        frames(&mut sh, &mut svc, 8);
        run(&mut sh, &mut svc, "CLICK");
        let frame = |sh: &Shell| match sh.view() {
            ShellView::Transition { frame, .. } => Some(frame),
            _ => None,
        };
        assert_eq!(frame(&sh), Some(0));
        frames(&mut sh, &mut svc, 1);
        assert_eq!(frame(&sh), Some(0), "needle still darting");
        frames(&mut sh, &mut svc, 8);
        assert_eq!(frame(&sh), None);
    }

    #[test]
    fn the_standard_shell_has_the_real_apps() {
        let mut sh = Shell::standard(Editor::new());
        let mut svc = MemoryServices::default();
        run(&mut sh, &mut svc, "LONG TURN-2 CLICK");
        match sh.view() {
            ShellView::Transition { to, .. } => match *to {
                ShellView::App {
                    view: AppView::About(a),
                    ..
                } => {
                    assert_eq!(a.lines[0], format!("Model {}", crate::services::MODEL_NAME))
                }
                v => panic!("{v:?}"),
            },
            v => panic!("{v:?}"),
        }
    }

    // ---- tokens ----

    #[test]
    fn wheel_tokens_parse() {
        use crate::transcript::Step::Gesture as G;
        assert_eq!(
            parse_steps("CLICK DCLICK LONG TURN+3 TURN-1 RELEASE-2 WAIT250").unwrap(),
            [
                G(Gesture::Click, Side::Right),
                G(Gesture::DoubleClick, Side::Right),
                G(Gesture::LongPress, Side::Right),
                G(Gesture::Turn(3), Side::Right),
                G(Gesture::Turn(-1), Side::Right),
                G(Gesture::PressEnd, Side::Right),
                G(Gesture::LongPressRelease { turned: -2 }, Side::Right),
                Step::Wait(250),
            ]
        );
        assert_eq!(
            parse_steps("CW PRESS 1").unwrap(),
            [
                Step::Input(Input::Encoder(EncoderEvent::Cw)),
                Step::Input(Input::Encoder(EncoderEvent::Press)),
                Step::Input(Input::Key(Key::Digit(1))),
            ]
        );
        for bad in [
            "TURN", "TURN3", "TURN+0", "TURN+x", "CLICK2", "LONGG", "RELEASE3", "WAITx",
        ] {
            assert!(parse_steps(bad).is_err(), "{bad}");
        }
        assert!(
            crate::parse_notation("CLICK").is_err(),
            "the Editor parser stays wheel-free"
        );
    }

    fn ks_shell(mode: u32) -> (Shell, MemoryServices) {
        let mut svc = MemoryServices::default();
        if mode != 99 {
            svc.prefs.insert(PREF_KEY_SOUND.into(), mode);
        }
        (Shell::standard(Editor::new()), svc)
    }

    #[test]
    fn key_sound_off_and_missing_queue_nothing() {
        for mode in [0u32, 99] {
            let (mut sh, mut svc) = ks_shell(mode);
            sh.input(Input::Key(Key::Digit(1)), &mut svc);
            sh.input(Input::KeyDown(Key::Digit(2)), &mut svc);
            assert!(sh.take_sound_cues().is_empty());
        }
    }

    struct Noisy(Option<AppSound>);
    impl App for Noisy {
        fn id(&self) -> AppId {
            AppId::from_static("t/noisy")
        }
        fn name(&self) -> &str {
            "Noisy"
        }
        fn wheel_use(&self) -> WheelUse {
            WheelUse {
                turn: false,
                click: false,
                double_click: false,
            }
        }
        fn on_wheel(&mut self, _: Wheel, _: Side, _: &mut dyn Services) {}
        fn on_key(&mut self, _: Input, _: &mut dyn Services) {}
        fn tick(&mut self, _: &mut dyn Services) {}
        fn view(&self) -> AppView<'_> {
            AppView::Draw(&[])
        }
        fn take_sound(&mut self) -> Option<AppSound> {
            self.0.take()
        }
    }

    struct Player(bool);
    impl App for Player {
        fn id(&self) -> AppId {
            AppId::from_static("plisp/player")
        }
        fn name(&self) -> &str {
            "Player"
        }
        fn wheel_use(&self) -> WheelUse {
            WheelUse::default()
        }
        fn on_wheel(&mut self, _: Wheel, _: Side, _: &mut dyn Services) {}
        fn on_key(&mut self, _: Input, _: &mut dyn Services) {}
        fn tick(&mut self, _: &mut dyn Services) {}
        fn on_suspend(&mut self, _: &mut dyn Services) {
            self.0 = false;
        }
        fn view(&self) -> AppView<'_> {
            AppView::Draw(&[])
        }
        fn set_demo(&mut self, on: bool, _: &mut dyn Services) -> bool {
            self.0 = on;
            on
        }
        fn demo_on(&self) -> bool {
            self.0
        }
    }

    /// CADR-0105: off by default, only the app in front, never in the menu or on an off device.
    #[test]
    fn only_the_app_in_front_gets_a_demo() {
        let mut svc = MemoryServices::default();
        let mut sh = Shell::new(Box::new(Calculator::new(Editor::new())), Vec::new()).unwrap();
        sh.register(|| Box::new(Player(false))).unwrap();
        assert!(
            !sh.set_demo(true, &mut svc) && !sh.demo_on(),
            "the Calculator has no player"
        );
        sh.open_menu(Side::Right, &mut svc);
        assert!(!sh.set_demo(true, &mut svc), "the menu is open");
        sh.leave_menu(1, TransitionKind::Launch, &mut svc);
        assert!(!sh.demo_on(), "off by default");
        assert!(sh.set_demo(true, &mut svc) && sh.demo_on());
        sh.open_menu(Side::Right, &mut svc);
        assert!(!sh.demo_on());
        assert!(
            !sh.set_demo(true, &mut svc),
            "the menu is open over the player"
        );
        sh.leave_menu(1, TransitionKind::Return, &mut svc);
        assert!(!sh.demo_on(), "the menu ended it");
        assert!(sh.set_demo(true, &mut svc));
        assert!(!sh.set_demo(false, &mut svc) && !sh.demo_on());
        sh.set_demo(true, &mut svc);
        sh.power_off(&mut svc);
        assert!(
            !sh.demo_on() && !sh.set_demo(true, &mut svc),
            "the device is off"
        );
    }

    #[test]
    fn show_app_switches_at_once() {
        let mut svc = MemoryServices::default();
        let mut sh = Shell::new(
            Box::new(Calculator::new(Editor::new())),
            vec![make::<Prefs>],
        )
        .unwrap();
        sh.boot(&mut svc);
        assert!(sh.show_app(AppId::PREFERENCES, Side::Right, &mut svc));
        let front = |sh: &Shell, id| {
            assert_eq!(sh.current_id(), id);
            assert!(!sh.menu_open());
            assert!(
                matches!(sh.view(), ShellView::App { .. }),
                "no boot, no transition"
            );
        };
        front(&sh, AppId::PREFERENCES);
        assert!(
            sh.show_app(AppId::PREFERENCES, Side::Right, &mut svc),
            "already in front"
        );
        assert!(!sh.show_app(AppId::from_static("plisp/none"), Side::Right, &mut svc));
        front(&sh, AppId::PREFERENCES);
        sh.open_menu(Side::Right, &mut svc);
        assert!(
            sh.show_app(AppId::CALCULATOR, Side::Right, &mut svc),
            "from the open menu"
        );
        front(&sh, AppId::CALCULATOR);
        sh.power_off(&mut svc);
        assert!(
            !sh.show_app(AppId::PREFERENCES, Side::Right, &mut svc),
            "off"
        );
        assert_eq!(sh.current_id(), AppId::CALCULATOR);
    }

    use portable_atomic::{AtomicU32, Ordering::Relaxed};
    static SUSPENDS: AtomicU32 = AtomicU32::new(0); // this test alone uses it
    struct Counts;
    impl App for Counts {
        fn id(&self) -> AppId {
            AppId::from_static("plisp/counts")
        }
        fn name(&self) -> &str {
            "Counts"
        }
        fn wheel_use(&self) -> WheelUse {
            WheelUse::default()
        }
        fn on_wheel(&mut self, _: Wheel, _: Side, _: &mut dyn Services) {}
        fn on_key(&mut self, _: Input, _: &mut dyn Services) {}
        fn tick(&mut self, _: &mut dyn Services) {}
        fn on_suspend(&mut self, _: &mut dyn Services) {
            SUSPENDS.fetch_add(1, Relaxed);
        }
        fn view(&self) -> AppView<'_> {
            AppView::Draw(&[])
        }
    }

    #[test]
    fn show_app_suspends_once_and_waits_for_the_rim_and_c() {
        let mut svc = MemoryServices::default();
        let mut sh = Shell::new(Box::new(Calculator::new(Editor::new())), Vec::new()).unwrap();
        sh.register(|| Box::new(Counts)).unwrap();
        let counts = AppId::from_static("plisp/counts");
        SUSPENDS.store(0, Relaxed);
        assert!(sh.show_app(counts, Side::Right, &mut svc));
        assert!(sh.show_app(AppId::CALCULATOR, Side::Right, &mut svc));
        assert_eq!(SUSPENDS.load(Relaxed), 1, "from in front");
        sh.show_app(counts, Side::Right, &mut svc);
        sh.open_menu(Side::Right, &mut svc);
        assert!(sh.show_app(AppId::CALCULATOR, Side::Right, &mut svc));
        assert_eq!(SUSPENDS.load(Relaxed), 2, "the menu did it; not again");
        sh.show_app(counts, Side::Right, &mut svc);
        sh.gesture(Gesture::PressStart, Side::Left, &mut svc);
        assert!(
            !sh.show_app(AppId::CALCULATOR, Side::Right, &mut svc),
            "the rim is pressed"
        );
        sh.gesture(Gesture::PressEnd, Side::Left, &mut svc);
        sh.input(Input::KeyDown(Key::C), &mut svc);
        assert!(
            !sh.show_app(AppId::CALCULATOR, Side::Right, &mut svc),
            "C is down"
        );
        assert_eq!(
            (sh.current_id(), SUSPENDS.load(Relaxed)),
            (counts, 2),
            "nothing changed"
        );
    }

    #[test]
    fn leaving_an_app_stops_its_sound_once() {
        fn noisy() -> Box<dyn App> {
            Box::new(Noisy(Some(AppSound::Sfx("hit".to_string()))))
        }
        let mut svc = MemoryServices::default();
        let mut sh = Shell::new(Box::new(Calculator::new(Editor::new())), Vec::new()).unwrap();
        assert_eq!(sh.take_app_sound(), None, "the calculator is silent");
        sh.register(noisy).unwrap();
        sh.open_menu(Side::Right, &mut svc);
        sh.leave_menu(1, TransitionKind::Launch, &mut svc);
        assert_eq!(sh.take_app_sound(), Some(AppSound::Sfx("hit".to_string())));
        sh.open_menu(Side::Right, &mut svc);
        assert_eq!(sh.take_app_sound(), Some(AppSound::Stop));
        assert_eq!(sh.take_app_sound(), None);
        sh.leave_menu(1, TransitionKind::Return, &mut svc);
        assert_eq!(sh.take_app_sound(), None);
    }

    #[test]
    fn key_sound_click_one_cue_per_press() {
        let (mut sh, mut svc) = ks_shell(1);
        sh.input(Input::Key(Key::Digit(1)), &mut svc);
        sh.input(Input::KeyDown(Key::Digit(2)), &mut svc);
        sh.input(Input::KeyUp(Key::Digit(2)), &mut svc);
        sh.input(Input::Key(Key::Add), &mut svc);
        assert_eq!(sh.take_sound_cues(), [SoundCue::Click; 3]);
        assert!(sh.take_sound_cues().is_empty(), "the queue drains to empty");
    }

    #[test]
    fn key_sound_tone_carries_the_key() {
        let (mut sh, mut svc) = ks_shell(2);
        sh.input(Input::Key(Key::Digit(7)), &mut svc);
        sh.input(Input::KeyDown(Key::Eq), &mut svc);
        assert_eq!(
            sh.take_sound_cues(),
            [SoundCue::Tone(Key::Digit(7)), SoundCue::Tone(Key::Eq)]
        );
    }

    #[test]
    fn key_sound_not_on_release_hold_text_encoder_or_wheel() {
        let (mut sh, mut svc) = ks_shell(1);
        sh.input(Input::KeyUp(Key::Digit(1)), &mut svc);
        sh.input(Input::Hold(Key::Digit(1)), &mut svc);
        sh.input(Input::Text('1'), &mut svc);
        sh.input(Input::Encoder(EncoderEvent::Cw), &mut svc);
        sh.input(Input::Encoder(EncoderEvent::Ccw), &mut svc);
        sh.input(Input::Encoder(EncoderEvent::Press), &mut svc);
        sh.gesture(Gesture::Turn(1), Side::Right, &mut svc);
        sh.gesture(Gesture::Click, Side::Right, &mut svc);
        sh.gesture(Gesture::LongPress, Side::Right, &mut svc);
        sh.gesture(Gesture::Turn(-1), Side::Right, &mut svc);
        assert!(sh.take_sound_cues().is_empty());
    }

    #[test]
    fn key_sound_wake_only_press_makes_no_cue() {
        let (mut sh, mut svc) = ks_shell(1);
        sh.power_off(&mut svc);
        sh.input(Input::KeyUp(Key::Digit(1)), &mut svc);
        sh.input(Input::KeyDown(Key::Digit(1)), &mut svc); // wakes
        assert!(!sh.is_off());
        assert!(sh.take_sound_cues().is_empty());
        sh.input(Input::Key(Key::Digit(2)), &mut svc);
        assert_eq!(sh.take_sound_cues(), [SoundCue::Click]);
    }

    #[test]
    fn key_sound_cap_drops_the_oldest() {
        let (mut sh, mut svc) = ks_shell(2);
        for n in 0..(SOUND_CUE_CAP as u8 + 3) {
            sh.input(Input::Key(Key::Digit(n % 10)), &mut svc);
        }
        let cues = sh.take_sound_cues();
        assert_eq!(cues.len(), SOUND_CUE_CAP);
        assert_eq!(
            cues[0],
            SoundCue::Tone(Key::Digit(3)),
            "0, 1, 2 were dropped"
        );
        assert_eq!(
            cues[SOUND_CUE_CAP - 1],
            SoundCue::Tone(Key::Digit((SOUND_CUE_CAP as u8 + 2) % 10))
        );
    }

    #[test]
    fn key_sound_out_of_range_pref_is_off() {
        for bad in [3u32, 255] {
            let (mut sh, mut svc) = ks_shell(bad);
            sh.input(Input::Key(Key::Digit(1)), &mut svc);
            assert!(sh.take_sound_cues().is_empty(), "{bad} is Off");
        }
    }

    #[test]
    fn key_sound_reads_the_pref_at_press_time() {
        let (mut sh, mut svc) = ks_shell(0);
        sh.input(Input::Key(Key::Digit(1)), &mut svc);
        svc.prefs.insert(PREF_KEY_SOUND.into(), 1);
        sh.input(Input::Key(Key::Digit(2)), &mut svc);
        svc.prefs.insert(PREF_KEY_SOUND.into(), 0);
        sh.input(Input::Key(Key::Digit(3)), &mut svc);
        assert_eq!(sh.take_sound_cues(), [SoundCue::Click]);
    }

    /// the maintainer, 2026-11-24: key clicks and tones are the Calculator's, not every app's.
    #[test]
    fn key_sound_is_the_calculators_only() {
        for pref in [1, 2] {
            let (mut sh, mut svc) = ks_shell(pref);
            sh.input(Input::Key(Key::Digit(5)), &mut svc);
            assert_eq!(sh.take_sound_cues().len(), 1, "the Calculator");
            run(&mut sh, &mut svc, "LONG");
            assert!(sh.menu_open());
            sh.input(Input::Key(Key::Digit(5)), &mut svc);
            assert!(sh.take_sound_cues().is_empty(), "the menu");
            run(&mut sh, &mut svc, "TURN-1 CLICK");
            frames(&mut sh, &mut svc, 120);
            assert_eq!(sh.current_id(), AppId::PREFERENCES);
            sh.input(Input::KeyDown(Key::Digit(5)), &mut svc);
            sh.input(Input::KeyUp(Key::Digit(5)), &mut svc);
            assert!(sh.take_sound_cues().is_empty(), "Preferences");
            // C leaves the app: the press was the app's, so it makes no sound.
            sh.input(Input::KeyDown(Key::C), &mut svc);
            sh.input(Input::KeyUp(Key::C), &mut svc);
            assert!(sh.take_sound_cues().is_empty(), "leaving an app");
            frames(&mut sh, &mut svc, 120);
            assert_eq!(sh.current_id(), AppId::CALCULATOR);
            sh.input(Input::Key(Key::Digit(5)), &mut svc);
            assert_eq!(sh.take_sound_cues().len(), 1, "the Calculator again");
            run(&mut sh, &mut svc, "LONG TURN-2 CLICK");
            frames(&mut sh, &mut svc, 120);
            assert_eq!(sh.current_id(), AppId::ABOUT);
            sh.input(Input::Key(Key::Digit(5)), &mut svc);
            assert!(sh.take_sound_cues().is_empty(), "About");
            // An installed app (the games).
            sh.register(|| Box::new(Noisy(None))).unwrap();
            run(&mut sh, &mut svc, "LONG");
            sh.leave_menu(1, TransitionKind::Launch, &mut svc);
            assert_eq!(sh.current_id(), AppId::from_static("t/noisy"));
            sh.input(Input::KeyDown(Key::Digit(5)), &mut svc);
            assert!(sh.take_sound_cues().is_empty(), "an app");
        }
    }
}

/// Boot and power animations (§16): lane P1.
#[cfg(test)]
mod power_tests {
    use super::*;
    use crate::keys::Key;
    use crate::services::{DeviceInfo, MemoryServices};
    use crate::view::AppView;

    /// `MemoryServices` plus a model name for `device_info`.
    #[derive(Default)]
    struct Svc {
        mem: MemoryServices,
        model: Option<&'static str>,
    }

    impl Services for Svc {
        fn load_state(&mut self) -> Option<Vec<u8>> {
            self.mem.load_state()
        }
        fn save_state(&mut self, bytes: &[u8]) {
            self.mem.save_state(bytes)
        }
        fn now_ms(&mut self) -> u64 {
            self.mem.now
        }
        fn power(&mut self) -> Option<PowerState> {
            self.mem.power
        }
        fn device_info(&mut self) -> DeviceInfo {
            DeviceInfo {
                model: self.model.unwrap_or(crate::services::MODEL_NAME).into(),
                ..DeviceInfo::default()
            }
        }
    }

    fn unplugged(level: u8) -> PowerState {
        PowerState {
            level_pct: level,
            plugged: false,
            charging: false,
        }
    }
    fn charging(level: u8) -> PowerState {
        PowerState {
            level_pct: level,
            plugged: true,
            charging: true,
        }
    }
    fn full() -> PowerState {
        PowerState {
            level_pct: 100,
            plugged: true,
            charging: false,
        }
    }

    /// A shell that has taken its baseline poll with `p`.
    fn with_power(p: Option<PowerState>) -> (Shell, Svc) {
        let mut sh = Shell::standard(Editor::new());
        let mut svc = Svc::default();
        svc.mem.power = p;
        sh.tick(&mut svc);
        (sh, svc)
    }

    /// Advance `ms` in `FRAME_MS` steps, ticking each step.
    fn run_ms(sh: &mut Shell, svc: &mut Svc, ms: u64) {
        for _ in 0..ms / FRAME_MS {
            svc.mem.tick(FRAME_MS);
            sh.tick(svc);
        }
    }

    fn anim(sh: &Shell) -> Option<(PowerAnimKind, u8, u8)> {
        sh.status().power_anim.map(|a| (a.kind, a.frame, a.frames))
    }

    fn kind(sh: &Shell) -> Option<PowerAnimKind> {
        anim(sh).map(|a| a.0)
    }

    fn boot_frame(sh: &Shell) -> Option<u8> {
        match sh.view() {
            ShellView::Boot { frame, .. } => Some(frame),
            _ => None,
        }
    }

    #[test]
    fn boot_runs_its_frames_then_the_calculator() {
        let mut sh = Shell::standard(Editor::new());
        let mut svc = Svc::default();
        sh.boot(&mut svc);
        assert!(sh.booting());
        sh.tick(&mut svc); // arms the frame clock
        assert_eq!(boot_frame(&sh), Some(0));
        let mut seen = Vec::new();
        for _ in 0..motion::BOOT_FRAMES {
            svc.mem.tick(FRAME_MS);
            sh.tick(&mut svc);
            seen.push(boot_frame(&sh));
        }
        let want: Vec<Option<u8>> = (1..motion::BOOT_FRAMES)
            .map(Some)
            .chain(core::iter::once(None))
            .collect();
        assert_eq!(seen, want);
        assert!(!sh.booting());
        assert!(matches!(
            sh.view(),
            ShellView::App {
                view: AppView::Calculator(_),
                ..
            }
        ));
    }

    #[test]
    fn boot_view_carries_the_model_name_and_the_calculator() {
        let mut sh = Shell::standard(Editor::new());
        let mut svc = Svc {
            model: Some("Scientific"),
            ..Svc::default()
        };
        sh.boot(&mut svc);
        match sh.view() {
            ShellView::Boot {
                frame,
                frames,
                name,
                art,
                to,
            } => {
                assert_eq!((frame, frames, name.as_str()), (0, 26, "Scientific"));
                assert_eq!(art, 0, "no pick: always picture 0");
                assert!(matches!(*to, ShellView::App { .. }));
            }
            v => panic!("{v:?}"),
        }
        let mut sh = Shell::standard(Editor::new());
        let mut svc = Svc {
            model: Some(""),
            ..Svc::default()
        };
        sh.boot(&mut svc);
        assert!(matches!(sh.view(), ShellView::Boot { name, .. } if name == crate::services::MODEL_NAME));
    }

    #[test]
    fn boot_art_is_the_targets_pick() {
        for pick in [
            0,
            1,
            motion::BOOT_ART_COUNT - 1,
            motion::BOOT_ART_COUNT,
            255,
        ] {
            let mut sh = Shell::standard(Editor::new());
            sh.set_boot_art(pick);
            sh.boot(&mut Svc::default());
            let want = pick % motion::BOOT_ART_COUNT;
            assert!(matches!(sh.view(), ShellView::Boot { art, .. } if art == want));
        }
    }

    #[test]
    fn the_first_key_ends_the_boot_and_is_delivered() {
        let mut sh = Shell::standard(Editor::new());
        let mut svc = Svc::default();
        sh.boot(&mut svc);
        sh.input(Input::Key(Key::Digit(7)), &mut svc);
        assert!(!sh.booting());
        assert!(sh.editor().view().buffer.contains('7'), "the key was typed");
    }

    #[test]
    fn the_first_gesture_ends_the_boot_and_is_delivered() {
        let mut sh = Shell::standard(Editor::new());
        let mut svc = Svc::default();
        sh.boot(&mut svc);
        sh.gesture(Gesture::LongPress, Side::Right, &mut svc);
        assert!(!sh.booting());
        assert!(sh.menu_open(), "the long press opened the menu");
    }

    #[test]
    fn no_boot_on_wake_from_off() {
        let mut sh = Shell::standard(Editor::new());
        let mut svc = Svc::default();
        sh.power_off(&mut svc);
        assert!(sh.is_off());
        sh.input(Input::Key(Key::Digit(1)), &mut svc); // wakes, consumed
        assert!(!sh.is_off());
        assert!(!sh.booting());
        assert_eq!(boot_frame(&sh), None);
    }

    #[test]
    fn boot_while_off_does_nothing() {
        let mut sh = Shell::standard(Editor::new());
        let mut svc = Svc::default();
        sh.power_off(&mut svc);
        sh.boot(&mut svc);
        assert!(!sh.booting());
    }

    #[test]
    fn plug_in_fires_after_the_debounce_and_plays_six_frames() {
        let (mut sh, mut svc) = with_power(Some(unplugged(50)));
        assert_eq!(anim(&sh), None);
        svc.mem.power = Some(charging(50));
        run_ms(&mut sh, &mut svc, 450);
        assert_eq!(anim(&sh), None, "still inside the debounce");
        while anim(&sh).is_none() {
            run_ms(&mut sh, &mut svc, FRAME_MS);
            assert!(svc.mem.now <= 700, "fires by 600 ms");
        }
        assert!(svc.mem.now >= 500, "not before the debounce");
        let mut frames = Vec::new();
        while let Some((k, f, n)) = anim(&sh) {
            assert_eq!((k, n), (PowerAnimKind::PlugIn, 6));
            frames.push(f);
            run_ms(&mut sh, &mut svc, FRAME_MS);
        }
        assert_eq!(frames, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn unplug_fires_and_plays_six_frames() {
        let (mut sh, mut svc) = with_power(Some(charging(50)));
        svc.mem.power = Some(unplugged(50));
        run_ms(&mut sh, &mut svc, 600);
        assert_eq!(
            anim(&sh).map(|a| (a.0, a.2)),
            Some((PowerAnimKind::Unplug, 6))
        );
        run_ms(&mut sh, &mut svc, 6 * FRAME_MS);
        assert_eq!(anim(&sh), None);
    }

    #[test]
    fn full_fires_when_charging_ends_at_a_hundred() {
        let (mut sh, mut svc) = with_power(Some(charging(99)));
        svc.mem.power = Some(full());
        run_ms(&mut sh, &mut svc, 600);
        assert_eq!(
            anim(&sh).map(|a| (a.0, a.2)),
            Some((PowerAnimKind::Full, 6))
        );
        run_ms(&mut sh, &mut svc, 6 * FRAME_MS);
        assert_eq!(anim(&sh), None);
        assert_eq!(sh.status().battery.map(|b| b.charging), Some(true));
    }

    #[test]
    fn plugging_into_a_full_battery_plays_only_the_plug_in() {
        let (mut sh, mut svc) = with_power(Some(unplugged(100)));
        svc.mem.power = Some(full());
        run_ms(&mut sh, &mut svc, 600);
        assert_eq!(kind(&sh), Some(PowerAnimKind::PlugIn));
        run_ms(&mut sh, &mut svc, 6 * FRAME_MS + 600);
        assert_eq!(anim(&sh), None, "no second animation for the same plug");
    }

    #[test]
    fn a_change_that_reverts_inside_the_debounce_fires_nothing_both_ways() {
        // plug then unplug within 500 ms
        let (mut sh, mut svc) = with_power(Some(unplugged(50)));
        svc.mem.power = Some(charging(50));
        run_ms(&mut sh, &mut svc, 300);
        svc.mem.power = Some(unplugged(50));
        run_ms(&mut sh, &mut svc, 1500);
        assert_eq!(anim(&sh), None);
        // unplug then plug within 500 ms
        let (mut sh, mut svc) = with_power(Some(charging(50)));
        svc.mem.power = Some(unplugged(50));
        run_ms(&mut sh, &mut svc, 300);
        svc.mem.power = Some(charging(50));
        run_ms(&mut sh, &mut svc, 1500);
        assert_eq!(anim(&sh), None);
        // full that flickers back to charging
        let (mut sh, mut svc) = with_power(Some(charging(99)));
        svc.mem.power = Some(full());
        run_ms(&mut sh, &mut svc, 300);
        svc.mem.power = Some(charging(99));
        run_ms(&mut sh, &mut svc, 1500);
        assert_eq!(anim(&sh), None);
    }

    #[test]
    fn the_first_poll_sets_the_baseline_without_an_animation() {
        for p in [charging(80), full(), unplugged(5)] {
            let (mut sh, mut svc) = with_power(Some(p));
            run_ms(&mut sh, &mut svc, 2000);
            assert_eq!(anim(&sh), None, "{p:?}");
        }
    }

    #[test]
    fn the_baseline_restarts_after_a_boot() {
        let (mut sh, mut svc) = with_power(Some(unplugged(50)));
        sh.boot(&mut svc);
        svc.mem.power = Some(charging(50)); // plugged before the first poll after the boot
        sh.tick(&mut svc);
        run_ms(&mut sh, &mut svc, 2000);
        assert_eq!(anim(&sh), None);
        assert_eq!(sh.status().battery.map(|b| b.charging), Some(true));
    }

    #[test]
    fn a_new_event_replaces_a_running_animation() {
        // Plug at 99 %: PlugIn starts ~550 ms in. The full (still plugged) is first seen 50 ms
        // after the plug-in and confirms 500 ms later, while the 300 ms plug-in is still running.
        let (mut sh, mut svc) = with_power(Some(unplugged(99)));
        svc.mem.power = Some(charging(99));
        run_ms(&mut sh, &mut svc, 250);
        svc.mem.power = Some(full());
        run_ms(&mut sh, &mut svc, 350);
        assert_eq!(kind(&sh), Some(PowerAnimKind::PlugIn));
        run_ms(&mut sh, &mut svc, 250);
        assert_eq!(kind(&sh), Some(PowerAnimKind::Full));
        assert!(
            anim(&sh).unwrap().1 <= 1,
            "the replacement restarted at frame 0"
        );
    }

    #[test]
    fn events_are_dropped_while_off_and_while_booting() {
        // off
        let (mut sh, mut svc) = with_power(Some(unplugged(50)));
        sh.power_off(&mut svc);
        svc.mem.power = Some(charging(50));
        run_ms(&mut sh, &mut svc, 1500);
        sh.input(Input::Key(Key::Digit(1)), &mut svc); // wake
        run_ms(&mut sh, &mut svc, 1500);
        assert_eq!(anim(&sh), None, "dropped, not queued");
        assert_eq!(
            sh.status().battery.map(|b| b.charging),
            Some(true),
            "the glyph shows it"
        );
        // booting
        let (mut sh, mut svc) = with_power(Some(unplugged(50)));
        sh.boot(&mut svc);
        sh.tick(&mut svc); // the baseline after the boot
        svc.mem.power = Some(charging(50));
        run_ms(&mut sh, &mut svc, 600);
        assert!(sh.booting());
        assert_eq!(anim(&sh), None);
        run_ms(&mut sh, &mut svc, 2000);
        assert_eq!(anim(&sh), None, "dropped, not queued");
    }

    #[test]
    fn a_running_animation_is_dropped_when_the_device_goes_off() {
        let (mut sh, mut svc) = with_power(Some(unplugged(50)));
        svc.mem.power = Some(charging(50));
        run_ms(&mut sh, &mut svc, 600);
        assert!(anim(&sh).is_some());
        sh.power_off(&mut svc);
        run_ms(&mut sh, &mut svc, FRAME_MS);
        assert_eq!(anim(&sh), None);
    }

    #[test]
    fn the_animation_plays_in_the_menu_without_touching_it() {
        let (mut sh, mut svc) = with_power(Some(unplugged(50)));
        sh.gesture(Gesture::LongPress, Side::Right, &mut svc);
        svc.mem.power = Some(charging(50));
        run_ms(&mut sh, &mut svc, 600);
        assert!(anim(&sh).is_some());
        assert!(sh.menu_open());
    }

    #[test]
    fn status_battery_steps_charging_and_low_blink() {
        let (mut sh, mut svc) = with_power(Some(unplugged(3)));
        let b = sh.status().battery.unwrap();
        assert_eq!(b.step, BatteryStep::Empty);
        assert!(b.low && !b.charging);
        // 1 Hz: the phase follows the clock the shell saw last (500, 1000, 1500, 2000).
        let mut phases = Vec::new();
        for _ in 0..4 {
            run_ms(&mut sh, &mut svc, 500);
            phases.push(sh.status().battery.unwrap().blink_on);
        }
        assert_eq!(phases, [false, true, false, true]);
        // 4 % and 15 % are low and steady (checked in both phases of the clock).
        for pct in [4, 15] {
            svc.mem.power = Some(unplugged(pct));
            for _ in 0..2 {
                run_ms(&mut sh, &mut svc, 500);
                let b = sh.status().battery.unwrap();
                assert!(b.low && b.blink_on && b.step == BatteryStep::Low, "{pct}");
            }
        }
        // 16 % is not.
        svc.mem.power = Some(unplugged(16));
        sh.tick(&mut svc);
        let b = sh.status().battery.unwrap();
        assert!(!b.low && b.blink_on && b.step == BatteryStep::Mid);
        // Plugged at a low level: not low, charging mark.
        svc.mem.power = Some(charging(3));
        run_ms(&mut sh, &mut svc, 600); // the plugged fact is debounced
        let b = sh.status().battery.unwrap();
        assert!(!b.low && b.charging && b.blink_on && b.step == BatteryStep::Empty);
        // The step boundaries.
        for (pct, step) in [
            (15, BatteryStep::Low),
            (16, BatteryStep::Mid),
            (70, BatteryStep::Mid),
            (71, BatteryStep::Full),
        ] {
            svc.mem.power = Some(unplugged(pct));
            sh.tick(&mut svc);
            assert_eq!(sh.status().battery.unwrap().step, step, "{pct}");
        }
    }

    #[test]
    fn no_power_information_means_no_glyph_and_no_animation() {
        let (mut sh, mut svc) = with_power(None);
        run_ms(&mut sh, &mut svc, 2000);
        assert_eq!(sh.status(), StatusView::default());
        // Power appearing later is a new baseline, not an event; vanishing again clears it.
        svc.mem.power = Some(charging(50));
        run_ms(&mut sh, &mut svc, 1000);
        assert_eq!(anim(&sh), None);
        assert!(sh.status().battery.is_some());
        svc.mem.power = None;
        sh.tick(&mut svc);
        assert_eq!(sh.status(), StatusView::default());
    }

    #[test]
    fn boot_step_starts_the_boot_and_power_steps_are_the_hosts() {
        let mut sh = Shell::standard(Editor::new());
        let mut svc = Svc::default();
        sh.step(Step::Boot, &mut svc);
        assert!(sh.booting());
        sh.step(Step::Plug, &mut svc);
        assert_eq!(svc.mem.power, None);
    }

    #[test]
    fn status_uses_the_confirmed_plugged_state() {
        let (mut sh, mut svc) = with_power(Some(unplugged(50)));
        svc.mem.power = Some(charging(50));
        run_ms(&mut sh, &mut svc, 100);
        assert_eq!(sh.status().battery.map(|b| b.charging), Some(false));
        svc.mem.power = Some(unplugged(50));
        run_ms(&mut sh, &mut svc, 1000);
        assert_eq!(sh.status().battery.map(|b| b.charging), Some(false));
        // confirmed: the mark and the animation agree
        svc.mem.power = Some(charging(50));
        run_ms(&mut sh, &mut svc, 600);
        assert_eq!(sh.status().battery.map(|b| b.charging), Some(true));
        assert_eq!(kind(&sh), Some(PowerAnimKind::PlugIn));
        // low follows the confirmed state too
        let (mut sh, mut svc) = with_power(Some(unplugged(5)));
        svc.mem.power = Some(charging(5));
        run_ms(&mut sh, &mut svc, 100);
        assert!(sh.status().battery.unwrap().low);
    }

    #[test]
    fn boot_is_a_cold_start_with_the_calculator_in_front() {
        let (mut sh, mut svc) = with_power(None);
        sh.gesture(Gesture::LongPress, Side::Right, &mut svc);
        run_ms(&mut sh, &mut svc, 500);
        assert!(sh.menu_open());
        sh.boot(&mut svc);
        assert!(!sh.menu_open());
        run_ms(&mut sh, &mut svc, 1400);
        assert!(!sh.booting());
        assert!(!sh.menu_open());
        assert!(matches!(
            sh.view(),
            ShellView::App {
                view: AppView::Calculator(_),
                ..
            }
        ));
        // from another app too
        let mut sh = Shell::standard(Editor::new());
        let mut svc = Svc::default();
        sh.gesture(Gesture::LongPress, Side::Right, &mut svc);
        sh.gesture(Gesture::Turn(-2), Side::Right, &mut svc);
        sh.gesture(Gesture::Click, Side::Right, &mut svc);
        assert_ne!(sh.current_id(), AppId::CALCULATOR);
        sh.boot(&mut svc);
        assert_eq!(sh.current_id(), AppId::CALCULATOR);
        assert!(matches!(
            sh.view(),
            ShellView::Boot { to, .. } if matches!(*to, ShellView::App { view: AppView::Calculator(_), .. })
        ));
    }

    #[test]
    fn full_plays_once_per_plug_session() {
        let (mut sh, mut svc) = with_power(Some(charging(99)));
        svc.mem.power = Some(full());
        run_ms(&mut sh, &mut svc, 600);
        assert_eq!(kind(&sh), Some(PowerAnimKind::Full));
        run_ms(&mut sh, &mut svc, 600);
        // a dip and a return, and a charging toggle at 100 %
        svc.mem.power = Some(charging(99));
        run_ms(&mut sh, &mut svc, 700);
        svc.mem.power = Some(full());
        run_ms(&mut sh, &mut svc, 700);
        assert_eq!(anim(&sh), None, "no replay");
        svc.mem.power = Some(charging(100));
        run_ms(&mut sh, &mut svc, 700);
        svc.mem.power = Some(full());
        run_ms(&mut sh, &mut svc, 700);
        assert_eq!(anim(&sh), None, "no replay");
        // a confirmed unplug re-arms it
        svc.mem.power = Some(unplugged(100));
        run_ms(&mut sh, &mut svc, 1000);
        svc.mem.power = Some(charging(99));
        run_ms(&mut sh, &mut svc, 1000);
        svc.mem.power = Some(full());
        run_ms(&mut sh, &mut svc, 600);
        assert_eq!(kind(&sh), Some(PowerAnimKind::Full));
    }

    #[test]
    fn wake_takes_a_new_baseline_even_if_nothing_ticked_while_off() {
        let (mut sh, mut svc) = with_power(Some(unplugged(50)));
        sh.power_off(&mut svc);
        svc.mem.power = Some(charging(50)); // changed while off; no tick happens
        sh.input(Input::Key(Key::Digit(1)), &mut svc); // wake
        run_ms(&mut sh, &mut svc, 2000);
        assert_eq!(anim(&sh), None);
        assert_eq!(sh.status().battery.map(|b| b.charging), Some(true));
        // and events work again afterwards
        svc.mem.power = Some(unplugged(50));
        run_ms(&mut sh, &mut svc, 600);
        assert_eq!(kind(&sh), Some(PowerAnimKind::Unplug));
    }
}
