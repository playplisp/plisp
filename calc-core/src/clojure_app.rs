//! The Clojure app host (CADR-0066; PCR1 B4, first slice). A `ClojureApp` is an `App` whose
//! handlers are Clojure: it reads and evaluates the app's source at its first launch, calls
//! `:init`, `:update`, `:view` and `:subs` (`docs/design/clojure-apps.md` §3, §4), and turns the
//! `:view` result into a flat draw list for the renderer (`AppView::Draw`).
//!
//! **Slice 1 scope** (the maintainer, 2026-11-22: run Snake on the real evaluator now). A handler runs
//! to its end in one call, with no preemption: WS-RT's sliced API (rt-pl faces A/B) comes later
//! and replaces only `call`. Sound effects go to the host (`App::take_sound`); others are dropped; `cx` holds `:now`,
//! `:screen`, an empty `:saved` and, where the host knows the date, `:today`. The app's screen size
//! is given by the target
//! (`AppSource::screen`); CADR-0072 is the direction for a display API.
use crate::app::{App, AppId, EvalAnswer, EvalRequest};
use crate::app::AppSound;
use crate::calc_view::CalcView;
use crate::declared_keys::DeclaredKeys;
use crate::env::{Env, Namespace};
use crate::eval::{Cx, eval};
use crate::eval_service;
use crate::keys::{Input, Key};
use crate::reader::read;
use crate::services::Services;
use crate::store::Saves;
use crate::value::{Arity, Form, Gc, Value};
use crate::view::{Align, AppView, DrawCmd, Font, Ink};
use crate::wheel::{Side, Wheel, WheelUse};
use alloc::borrow::Cow;
use alloc::collections::{BTreeSet, VecDeque};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::Cell;

/// The host prelude: the pure services (`plisp.rand`, `plisp.hash`), `plisp.app`, and core
/// functions the evaluator lacks, in the evaluator's own subset.
pub const PRELUDE: &str = include_str!("clojure_app_prelude.clj");
/// `plisp.game`, the game helpers (`docs/design/game-macros.md` §5), for apps that require it.
#[cfg(not(feature = "omit-game"))]
pub const GAME: &str = include_str!(concat!(env!("OUT_DIR"), "/plisp_game.clj"));
/// Left out of this build (`omit-game`): empty, so no text is linked.
#[cfg(feature = "omit-game")]
pub const GAME: &str = "";
/// `plisp.turns`, turn games over the link (CADR-0183), for apps that require it.
#[cfg(not(feature = "omit-link-games"))]
pub const TURNS: &str = include_str!("plisp_turns.clj");
/// Left out of this build (`omit-link-games`): empty, so no text is linked.
#[cfg(feature = "omit-link-games")]
pub const TURNS: &str = "";
/// `plisp.live`, real-time games over the link (CADR-0183), for apps that require it.
#[cfg(not(feature = "omit-link-games"))]
pub const LIVE: &str = include_str!("plisp_live.clj");
/// Left out of this build (`omit-link-games`): empty, so no text is linked.
#[cfg(feature = "omit-link-games")]
pub const LIVE: &str = "";
/// `plisp.view`, layout on a screen of any size (CADR-0197), for apps that require it. Its one
/// source is calc-core/src/plisp/view.clj (plisp-ref/ keeps a tested copy for the bb app runner).
#[cfg(not(feature = "omit-view"))]
pub const VIEW: &str = include_str!("plisp/view.clj");
/// Left out of this build (`omit-view`): empty, so no text is linked.
#[cfg(feature = "omit-view")]
pub const VIEW: &str = "";
/// The built-in libraries, by name, in the order of their code images (`image::libs`).
pub const LIBS: [(&str, &str); 5] = [
    ("prelude", PRELUDE),
    ("plisp.game", GAME),
    ("plisp.turns", TURNS),
    ("plisp.live", LIVE),
    ("plisp.view", VIEW),
];
/// The least screen every app must work on (`hw/screen/panel.json` `logical_min`, CADR-0194, CADR-0197).
pub const MIN_SCREEN: (i32, i32) = (160, 120);
/// The screen of an app with no `:screen :stretch`: it was made for 128x64 and is drawn boxed.
pub const BOXED_SCREEN: (i32, i32) = (128, 64);
/// `docs/design/clojure-apps.md` §5 limits.
pub const MAX_DRAW_CMDS: usize = 512;
pub const MAX_TEXT_CHARS: usize = 64;
pub const MAX_GROUP_DEPTH: usize = 4;
/// `:frames` is 0 to 20 (CADR-0066 Decision 3).
pub const MAX_FRAMES: u32 = 20;
/// Eval steps one handler call may take before it is stopped as an app error (the TB-13 stub
/// host's budget, CADR-0066 Context). Slice 1 has no preemption, so this bounds a hang.
pub const STEP_BUDGET: u32 = 200_000;
/// Draw coordinates and sizes are within ±`MAX_COORD` (far outside any panel), so no sum the
/// host or the renderer makes can overflow `i32`.
pub const MAX_COORD: i32 = 32_767;

/// A Clojure app's source: a built-in baked into the build (CADR-0066 Decision 6: `include_str!`
/// until DG-6), or source a host installed at run time (the embed's `install`, minor 6).
#[derive(Debug, Clone)]
pub struct AppSource {
    /// The manifest `:id` without the colon (`plisp/snake`), or the id the installer gave.
    pub id: AppId,
    /// The menu name (the manifest `:name`, or the installer's name).
    pub name: Cow<'static, str>,
    /// The source files, in any order: the loader puts each after the files its `ns` form requires (CADR-0199). A built-in borrows
    /// its baked text (a `static`, so it costs no heap); installed source owns its text.
    pub files: Cow<'static, [Cow<'static, str>]>,
    /// The var holding the app map, `ns/name` (`plisp.snake.app/snake`).
    pub app_var: Cow<'static, str>,
    /// The screen the app draws on, in pixels (until the display API, CADR-0072).
    pub screen: (i32, i32),
    /// True for a built-in: the manifest's `:id` and `:name` must match `id` and `name`. False
    /// for installed source: the installer's id and name win, and the source is not rewritten
    /// (a remix of Snake keeps `:plisp/snake` in its `defapp` and installs as `user/snake`).
    pub check_manifest: bool,
}

impl AppSource {
    /// A built-in app from baked files, usable in a `static`.
    pub const fn baked(
        id: AppId,
        name: &'static str,
        files: &'static [Cow<'static, str>],
        app_var: &'static str,
        screen: (i32, i32),
    ) -> AppSource {
        AppSource {
            id,
            name: Cow::Borrowed(name),
            files: Cow::Borrowed(files),
            app_var: Cow::Borrowed(app_var),
            screen,
            check_manifest: true,
        }
    }
}

/// A built-in's `static` source, or an installed app's shared one.
enum Src {
    Baked(&'static AppSource),
    Installed(Rc<AppSource>),
}

impl core::ops::Deref for Src {
    type Target = AppSource;
    fn deref(&self) -> &AppSource {
        match self {
            Src::Baked(s) => s,
            Src::Installed(s) => s,
        }
    }
}

/// One running Clojure app.
pub struct ClojureApp {
    src: Src,
    st: Option<Running>,
    /// Set by the first error; the app is not called again (CADR-0066 Decision 2).
    error: Option<Vec<DrawCmd>>,
    /// The first error's whole message (the screen shows its first 21 characters).
    error_text: String,
    /// The next `on_resume` is the one right after launch: it runs `:init`, not `[:app/resume]`.
    launched: bool,
    /// Between `on_resume` and `on_suspend`.
    front: bool,
    /// The target's power state, read at each event (`Services::power`), for the screen map.
    power: Option<crate::services::PowerState>,
    /// The Sound and Volume preferences as of the last call, for the `cx`'s `:sound`.
    sound_prefs: (bool, u32),
    /// SHIFT was pressed and no other key since (CADR-0091): the next C opens the instructions
    /// screen instead of leaving the app, so the app is not at its root while it is set.
    shift: bool,
    /// The newest song (or stop) and the newest sound effect, until the host takes them.
    sound: Sounds,
    /// What it saves (`crate::store`).
    saves: Saves,
    /// `:uses #{:eval}` (CONTRACTS §20.2): what it asks the person's evaluator for.
    /// The Calculator's last good view (CONTRACTS §20.4): it stays when the app fails.
    calc: Option<CalcView>,
    keys: Option<Rc<DeclaredKeys>>,
    uses_eval: bool,
    /// `:screen :stretch` in the manifest: the app lays out for any screen of at least
    /// `MIN_SCREEN` (CADR-0197). Else it was made for `BOXED_SCREEN` and is drawn boxed in the middle.
    stretch: bool,
    asks: VecDeque<EvalRequest>,
    /// `:uses #{:io}` (CADR-0137, CONTRACTS §20.7): its `:io/` effects reach `Services::io`.
    uses_io: bool,
    /// The `[:io/data ..]`, `[:io/error ..]` and `[:link/..]` events for its next updates.
    host_events: VecDeque<Value>,
    /// `:uses #{:link}` (CADR-0182): it may link with the same app on another calculator.
    uses_link: bool,
    /// The link the shell gave it, while it is in front and awake.
    link: Option<crate::link::Link>,
    /// `:uses` `:serial`, `:file`, `:tool`, `:sign` (CADR-0215, CONTRACTS §20.12).
    uses_host: HostUses,
    /// `:parts` in the manifest (CADR-0306, PART1-T0): the add-on part ids the app talks to,
    /// sorted, so a simulator can offer to plug them in. Only a hint: the app still reads the bus.
    parts: Vec<String>,
    /// The open serial ports, by the host's name, and the tag of each.
    serial_tags: Vec<(String, Value)>,
    /// The running tools, by job number, and the tag of each.
    tool_jobs: Vec<(u32, Value)>,
    /// The events of its host capabilities (CADR-0215), apart from `host_events`: the pins' reset
    /// at suspend and sleep does not touch them, so a tool's end is never lost.
    from_host: VecDeque<Value>,
    /// It failed: tell the host to release its ports and tools at the next call that can.
    release_due: bool,
    /// `tick` is running: `:view` waits for its end, so several events cost one drawing.
    view_waits: bool,
    /// The model changed since the last `:view`.
    view_due: bool,
    /// `(:eval cx)`: `:vars` as they are now. `Nil` until the shell says.
    vars: Value,
}

/// Whether this host plays apps' sounds (`Shell::take_app_sound`): the `:sound` capability.
static SOUND: portable_atomic::AtomicBool = portable_atomic::AtomicBool::new(false);

/// The host's keep-alive, called at every step-budget poll (every 256 evaluation steps) of every app,
/// its load included: the device feeds its watchdog there, so a long load on a slow board is not
/// taken for a hang. Null: none.
static KEEPALIVE: portable_atomic::AtomicPtr<()> = portable_atomic::AtomicPtr::new(core::ptr::null_mut());

/// A host whose watchdog must be fed while an app evaluates sets it once, before it runs an app. It
/// must be quick, and must not call `Services` or evaluate.
pub fn set_keepalive(feed: Option<fn()>) {
    let p = feed.map_or(core::ptr::null_mut(), |f| f as *mut ());
    KEEPALIVE.store(p, portable_atomic::Ordering::Relaxed);
}

fn keepalive() {
    let p = KEEPALIVE.load(portable_atomic::Ordering::Relaxed);
    if !p.is_null() {
        // SAFETY: only `set_keepalive` stores here, and only a `fn()` cast to a pointer.
        let f: fn() = unsafe { core::mem::transmute::<*mut (), fn()>(p) };
        f();
    }
}

/// A host that plays apps' sounds says so before it runs an app. Without it an app's `:caps`
/// say no sound and its sound effects are dropped.
pub fn set_sound(on: bool) {
    SOUND.store(on, portable_atomic::Ordering::Relaxed);
}

fn has_sound() -> bool {
    SOUND.load(portable_atomic::Ordering::Relaxed)
}

/// What the effects of a call asked for: the last song (or stop), the last sound effect.
#[derive(Default, Debug, PartialEq)]
struct Sounds {
    song: Option<AppSound>,
    sfx: Option<AppSound>,
}

/// The sounds in an effects vector. Other effects, and malformed ones, are dropped.
fn sounds_of(effects: &Value) -> Sounds {
    let mut out = Sounds::default();
    for e in items(effects).unwrap_or(&[]) {
        let Some([tag, rest @ ..]) = items(e) else {
            continue;
        };
        match (kw(tag), rest) {
            (Some("sfx"), [id, ..]) => {
                if let Some(id) = kw(id) {
                    out.sfx = Some(AppSound::Sfx(id.to_string()));
                }
            }
            (Some("chip/song"), [song, ..]) => {
                if let Some(b) = song_bytes(song) {
                    out.song = Some(AppSound::Song(b));
                }
            }
            (Some("chip/off"), []) => out.song = Some(AppSound::Stop),
            _ => {}
        }
    }
    out
}

/// A song value's SNG1 bytes: text (`song_text`) or `defsong`'s map.
fn song_bytes(song: &Value) -> Option<Vec<u8>> {
    if let Value::Str(s) = song {
        return crate::song_text::bytes(s).ok();
    }
    let bytes = map_get(song, "song/bytes")?;
    let all = items(&bytes)?;
    if all.is_empty() || all.len() > crate::song_text::MAX_SONG {
        return None;
    }
    all.iter()
        .map(|v| match v {
            Value::Int(n) => u8::try_from(*n).ok(),
            _ => None,
        })
        .collect()
}

/// An app's instructions screen (CADR-0091), from the manifest's `:help`.
struct Help {
    /// The lines under the app's name, as the manifest gives them.
    lines: Vec<String>,
    /// `:theme :dark`: light text on a dark screen (Paddle's own look).
    dark: bool,
    /// The screen is showing: the app gets no input, frame or timer until it closes.
    open: bool,
    /// Its draw list, made when it opens.
    screen: Vec<DrawCmd>,
}

/// A handler, found again on every call so a live edit reaches the running app
/// (`docs/design/game-macros.md`): the `defapp` form's expression (`step`, `view/draw`),
/// evaluated in the namespace that declared it. An app map made without `defapp` holds plain
/// function values.
#[derive(Clone)]
enum Handler {
    Named(Gc<Namespace>, Form),
    Value(Value),
}

/// A demo in play (CADR-0105): the app's own player is asked what to press.
struct Demo {
    /// When to ask next.
    at: u64,
    /// The key the player holds.
    held: Option<String>,
    /// The models of the last asks, oldest first: the player also sees the game two asks late.
    seen: Vec<Value>,
    /// When the game was first seen over.
    over_at: Option<u64>,
    /// The game's `:state` at the last look. A change rests the player for one `:demo-every`, so
    /// a viewer sees the new state, and lets go of its key.
    state: Option<Value>,
    seed: u32,
}

/// The time between two asks, unless the manifest's `:demo-every` says more.
const DEMO_EVERY_MS: u64 = 100;
/// How long a finished game stays on screen before the demo starts it again.
const DEMO_REST_MS: u64 = 2000;
/// How many asks ago `:late` is: 0.2 s at the default pace.
const DEMO_LATE: usize = 2;

struct Running {
    env: Env,
    /// The host-library forms loaded so far; a live edit loads more (`Shake`).
    shake: Shake,
    budget: Budget,
    update: Handler,
    view_fn: Handler,
    subs: Option<Handler>,
    raw_keys: bool,
    model: Value,
    view: Vec<DrawCmd>,
    frames: u32,
    timer_at: Option<u64>,
    /// The `:timer` time that already fired: it fires once (`docs/design/clojure-apps.md` §3.4),
    /// even while `:subs` keeps returning it.
    timer_fired: Option<u64>,
    next_frame_at: Option<u64>,
    /// The instructions screen (CADR-0091). It opens at launch.
    help: Help,
    /// The app's demo player (`:demo`), how often it is asked, and the demo in play.
    player: Option<Handler>,
    player_every: u64,
    demo: Option<Demo>,
    /// The user macros of the live edits so far: one edit's `defmacro` expands in the next
    /// (CADR-0171). New at each launch.
    macros: crate::expand::Expander,
}

impl ClojureApp {
    /// A built-in (no heap: the source is a `static`).
    pub fn new(src: &'static AppSource) -> ClojureApp {
        Self::with(Src::Baked(src))
    }

    /// An installed app (the embed's `install`).
    pub fn installed(src: Rc<AppSource>) -> ClojureApp {
        Self::with(Src::Installed(src))
    }

    fn with(src: Src) -> ClojureApp {
        ClojureApp {
            src,
            st: None,
            error: None,
            error_text: String::new(),
            launched: false,
            front: false,
            power: None,
            sound_prefs: (true, 0),
            shift: false,
            sound: Sounds::default(),
            saves: Saves::default(),
            calc: None,
            keys: None,
            uses_eval: false,
            stretch: false,
            asks: VecDeque::new(),
            uses_io: false,
            host_events: VecDeque::new(),
            uses_link: false,
            link: None,
            uses_host: HostUses::default(),
            parts: Vec::new(),
            serial_tags: Vec::new(),
            tool_jobs: Vec::new(),
            from_host: VecDeque::new(),
            release_due: false,
            view_waits: false,
            view_due: false,
            vars: Value::Nil,
        }
    }

    /// Tell the app the person's `ans` and memory before its first call (`(:eval cx)`, CONTRACTS
    /// §20.2): at a launch and at a return. An app that does not evaluate ignores it.
    pub fn set_eval_vars(&mut self, ans: Option<&str>, memory_nonzero: Option<bool>) {
        self.vars = eval_service::vars_value(ans, memory_nonzero);
    }

    /// Read and evaluate `src` as a launch would, and check its app map, without calling any
    /// handler. An installer calls it first, so it can refuse source that would only show APP
    /// ERROR. Top-level forms are pure (`docs/design/clojure-apps.md` §3.1), so evaluating them
    /// again at launch changes nothing. The error names the namespace and the form.
    pub fn check(src: &AppSource) -> Result<(), String> {
        let (_env, app, named, _budget, _shake) = load(src, 0)?;
        prepare(src, &app, &named).map(|_| ())
    }

    /// `vm::census` of the running app (benchmark): approximate, see there.
    #[doc(hidden)]
    pub fn census(&self) -> [usize; 11] {
        self.st.as_ref().map_or([0; 11], |st| crate::vm::census(&st.env))
    }

    /// About how many heap bytes the running app's code takes: the `Form` trees of every
    /// function a var holds (each arity counted once, each shared name once), without the
    /// allocator's own overhead. The benchmark logs it (runtime roadmap 4.0): it is the part of
    /// the heap that code in flash (CADR-0088 F3) can take off. 0 if the app is not running.
    pub fn code_bytes(&self) -> usize {
        let Some(st) = self.st.as_ref() else {
            return 0;
        };
        let word = core::mem::size_of::<usize>();
        let node = core::mem::size_of::<Form>();
        let mut arities: BTreeSet<usize> = BTreeSet::new();
        let mut texts: BTreeSet<usize> = BTreeSet::new();
        let mut total = 0;
        let mut stack: Vec<&Form> = Vec::new();
        let roots: Vec<Value> = st
            .env
            .namespaces()
            .iter()
            .flat_map(|ns| {
                ns.vars
                    .borrow()
                    .values()
                    .filter_map(|v| v.root.borrow().clone())
                    .collect::<Vec<_>>()
            })
            .collect();
        for v in &roots {
            let Value::Fn(c) = v else { continue };
            if !arities.insert(Gc::as_ptr(&c.arities) as *const u8 as usize) {
                continue;
            }
            total += 2 * word + c.arities.len() * core::mem::size_of::<Arity>();
            for a in c.arities.iter() {
                for part in [&a.params, &a.body] {
                    if !part.is_static() {
                        total += 2 * word + part.len() * node;
                    }
                    stack.extend(part.iter());
                }
            }
        }
        while let Some(f) = stack.pop() {
            match f {
                Form::Symbol(t) | Form::Keyword(t) | Form::Str(t) => {
                    if !t.is_static() && texts.insert(t.as_str().as_ptr() as usize) {
                        total += 2 * word + t.len();
                    }
                }
                Form::List(v) | Form::Vector(v) | Form::Set(v) => {
                    if !v.is_static() {
                        total += v.len() * node;
                    }
                    stack.extend(v.iter());
                }
                Form::Map(kv) => {
                    if !kv.is_static() {
                        total += kv.len() * 2 * node;
                    }
                    for (k, v) in kv.iter() {
                        stack.push(k);
                        stack.push(v);
                    }
                }
                Form::BigInt(_) | Form::Decimal(..) => total += 4 * word,
                Form::Ratio(..) => total += 8 * word,
                _ => {}
            }
        }
        total
    }

    /// The code words of the loaded app's functions, and whether each is in flash (`vm::words`; for
    /// the generator and its test only).
    #[doc(hidden)]
    pub fn words(&self) -> Vec<(String, bool)> {
        self.st.as_ref().map(|st| crate::vm::words(&st.env)).unwrap_or_default()
    }

    /// The add-on parts the app's manifest names in `:parts` (CADR-0306), sorted; empty before it
    /// launches. The simulator's parts tray offers to plug them in (PART1-TRAY).
    pub fn parts(&self) -> &[String] {
        &self.parts
    }

    /// True once a handler failed (the APP ERROR screen shows).
    pub fn failed(&self) -> bool {
        self.error.is_some()
    }

    /// The first error's message, or "" (for logs and tests).
    pub fn error_text(&self) -> &str {
        &self.error_text
    }

    /// The keys and the reason of the newest refused save, once: for the shell's notice (§3.9, §7.5).
    pub fn take_refused(&mut self) -> Option<(Vec<String>, crate::services::SaveError)> {
        self.saves.take_notice()
    }

    /// Try the carried writes once more, before the app's state goes (an eviction, a power off).
    pub fn retry_saves(&mut self, svc: &mut dyn Services) {
        self.saves.retry(self.src.id.as_str(), svc);
    }

    /// The last store or eval effect the host did not do, and why, or "" (for logs and tests).
    pub fn store_log(&self) -> &str {
        self.saves.log()
    }

    fn fail(&mut self, what: &str) {
        // A failed app gives up its link (CADR-0182 decision 6), and its host ports and tools at the
        // next call that has the services.
        if let Some(l) = &self.link {
            l.close();
        }
        if self.uses_host != HostUses::default() {
            self.release_due = true;
        }
        let (what, at) = what.split_once(AT).unwrap_or((what, ""));
        self.error_text = if at.is_empty() { what.to_string() } else { format!("{what}, at {at}") };
        let mut kind: String = what.chars().take(21).collect();
        if kind.is_empty() {
            kind = "error".to_string();
        }
        self.error = Some(vec![
            DrawCmd::Clear,
            DrawCmd::Text {
                x: 0,
                y: 0,
                text: "APP ERROR".to_string(),
                font: Font::Normal,
                align: Align::Left,
                ink: Ink::Black,
            },
            DrawCmd::Text {
                x: 0,
                y: 11,
                text: kind,
                font: Font::Normal,
                align: Align::Left,
                ink: Ink::Black,
            },
            DrawCmd::Text {
                x: 0,
                y: 22,
                text: at.chars().take(21).collect(),
                font: Font::Normal,
                align: Align::Left,
                ink: Ink::Black,
            },
        ]);
        self.st = None;
        self.asks.clear();
        self.keys = None;
    }

    /// The screen the app lays out for: the target's, or `BOXED_SCREEN` for an app that does not
    /// stretch (CADR-0197). The Calculator's view map is laid out by the renderer, so it always stretches.
    fn app_screen(&self) -> (i32, i32) {
        let (w, h) = self.src.screen;
        // A screen no bigger than 128 x 64 (the 128 x 32 panels) is the app's own, as before.
        let small = w <= BOXED_SCREEN.0 && h <= BOXED_SCREEN.1;
        if self.stretch || small || self.src.id == AppId::CALCULATOR {
            self.src.screen
        } else {
            BOXED_SCREEN
        }
    }

    /// Where a boxed app's screen sits on the target's: in the middle, or `None` when it fills it.
    fn box_at(&self) -> Option<(i32, i32)> {
        let (w, h) = self.src.screen;
        let (bw, bh) = self.app_screen();
        ((bw, bh) != (w, h)).then(|| ((w - bw).max(0) / 2, (h - bh).max(0) / 2))
    }

    /// The screen map handlers get (`(:screen cx)` and `:view`'s second argument): `{:w :h}`, and
    /// `:battery {:level 0-100 :charging b :plugged b}` when the target knows it (CADR-0078: the app
    /// owns the whole screen, so the system status is data it may draw).
    fn screen_map(&self) -> Value {
        let (w, h) = self.app_screen();
        let kv = |k: &str, v: Value| (Value::keyword(k), v);
        let mut entries = vec![kv("w", Value::Int(w as i64)), kv("h", Value::Int(h as i64))];
        if let Some(p) = self.power {
            let battery = Value::map(vec![
                kv("level", Value::Int(p.level_pct as i64)),
                kv("charging", Value::Bool(p.charging)),
                kv("plugged", Value::Bool(p.plugged)),
            ])
            .unwrap_or(Value::Nil);
            entries.push(kv("battery", battery));
        }
        Value::map(entries).unwrap_or(Value::Nil)
    }

    /// What the host says now, kept for the calls of this event.
    fn read_host(&mut self, svc: &mut dyn Services) {
        self.power = svc.power();
        self.sound_prefs = (
            crate::prefs::sound_from_pref(svc.pref_get(crate::view::PREF_SOUND)),
            crate::prefs::volume_from_pref(svc.pref_get(crate::view::PREF_VOLUME)),
        );
    }

    /// `:sound` (`docs/design/clojure-apps.md` §3.2). A host that plays no sound has no output.
    fn sound_map(&self) -> Value {
        let (on, volume) = self.sound_prefs;
        let output = match (has_sound(), on) {
            (false, _) => "none",
            (_, false) => "muted",
            _ => "speaker",
        };
        Value::map(vec![
            (Value::keyword_static("output"), Value::keyword(output)),
            (Value::keyword_static("volume"), Value::Int(i64::from(volume) * 10)),
        ])
        .unwrap_or(Value::Nil)
    }

    /// `saved` is for `init` only; an empty map elsewhere.
    fn cx(&self, now: u64, today: Option<crate::services::Date>, saved: Option<Value>) -> Value {
        let kv = |k: &str, v: Value| (Value::keyword(k), v);
        let screen = self.screen_map();
        let empty = Value::map(Vec::new()).unwrap_or(Value::Nil);
        let caps = Value::map(vec![
            kv("sound", Value::Bool(has_sound())),
            kv("link", Value::Bool(self.uses_link && self.link.is_some())),
        ])
        .unwrap_or(Value::Nil);
        let mut cx = vec![
            kv("now", Value::Int(now.min(i64::MAX as u64) as i64)),
            kv("screen", screen),
            kv("saved", saved.unwrap_or(empty)),
            kv("caps", caps),
            kv("sound", self.sound_map()),
        ];
        if let Some(d) = today.and_then(|d| d.iso()) {
            cx.push(kv("today", Value::string(&d)));
        }
        if self.uses_eval {
            cx.push(kv("eval", self.vars.clone()));
        }
        Value::map(cx).unwrap_or(Value::Nil)
    }

    /// Make the instructions screen's draw list (CADR-0091).
    fn draw_help(&mut self) {
        let screen = self.src.screen;
        let name = self.src.name.to_string();
        if let Some(st) = self.st.as_mut() {
            st.help.screen = help_draw(&name, &st.help, screen);
        }
    }

    /// SHIFT then C (CADR-0091): show the instructions. The app first gets `[:app/resume]`, as
    /// on a return from the menu, so a game in play pauses and lets go of its keys.
    fn open_help(&mut self, svc: &mut dyn Services) {
        if self.st.as_ref().is_some_and(|s| !s.help.open) {
            self.send(event("app/resume", None), svc);
        }
        if let Some(st) = self.st.as_mut() {
            st.help.open = true;
        }
        self.draw_help();
    }

    /// True while the instructions screen shows.
    pub fn help_open(&self) -> bool {
        self.st.as_ref().is_some_and(|s| s.help.open)
    }

    fn close_help(&mut self) {
        if let Some(st) = self.st.as_mut() {
            st.help.open = false;
        }
    }

    /// Read and evaluate the source, then call `:init` (the first launch).
    fn launch(&mut self, svc: &mut dyn Services) {
        let now = svc.now_ms();
        self.read_host(svc);
        let loaded = load(&self.src, now).and_then(|(env, app, named, budget, shake)| {
            prepare(&self.src, &app, &named).map(|p| (env, budget, shake, p, help_of(&app)))
        });
        match loaded {
            Ok((env, budget, shake, p, help)) => {
                let Prepared {
                    init,
                    update,
                    view_fn,
                    subs,
                    raw_keys,
                    player,
                    player_every,
                    saves,
                    uses_eval,
                    uses_io,
                    uses_link,
                    uses_host,
                    stretch,
                    keys,
                    parts,
                } = p;
                self.stretch = stretch;
                self.parts = parts;
                self.saves = saves;
                self.uses_eval = uses_eval;
                self.uses_io = uses_io;
                self.uses_link = uses_link;
                self.uses_host = uses_host;
                self.serial_tags.clear();
                self.tool_jobs.clear();
                self.from_host.clear();
                self.release_host(svc);
                self.host_events.clear();
                self.keys = keys;
                let saved = self.saves.load(self.src.id.as_str(), svc);
                let cx = self.cx(now, svc.today(), Some(saved));
                let out = match call(&self.src, &env, &budget, &init, vec![cx]) {
                    // (`init` is a `Handler`: `call` finds it again by name.)
                    Ok(v) => v,
                    Err(e) => return self.fail(&e),
                };
                let Some((model, fx)) = model_of(&out) else {
                    return self.fail(":init: not [model effects]");
                };
                self.st = Some(Running {
                    env,
                    shake,
                    budget,
                    update,
                    view_fn,
                    subs,
                    raw_keys,
                    model,
                    view: Vec::new(),
                    frames: 0,
                    timer_at: None,
                    timer_fired: None,
                    next_frame_at: None,
                    help,
                    player,
                    player_every,
                    demo: None,
                    macros: crate::expand::Expander::new(),
                });
                if self.save(&fx, svc) {
                    self.open_link();
                    self.ask(&fx);
                    self.io(&fx, svc);
                    self.host_fx(&fx, svc);
                    self.link_send(&fx, now);
                    self.refresh(now);
                    self.draw_help();
                }
            }
            Err(e) => self.fail(&e),
        }
    }
}

/// The handlers and flags read from a loaded app map.
struct Prepared {
    init: Handler,
    update: Handler,
    view_fn: Handler,
    subs: Option<Handler>,
    raw_keys: bool,
    player: Option<Handler>,
    player_every: u64,
    saves: Saves,
    uses_eval: bool,
    uses_io: bool,
    uses_link: bool,
    uses_host: HostUses,
    stretch: bool,
    keys: Option<Rc<DeclaredKeys>>,
    parts: Vec<String>,
}

/// The capabilities of a hosted target an app declares (CADR-0215).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct HostUses {
    serial: bool,
    file: bool,
    tool: bool,
    sign: bool,
}

/// Check the app map (the manifest, for a built-in) and find its handlers.
fn prepare(src: &AppSource, app: &Value, named: &Named) -> Result<Prepared, String> {
    let get = |k: &str| map_get(app, k);
    if src.check_manifest {
        let id_ok = get("id").is_some_and(|v| kw(&v) == Some(src.id.as_str()));
        let name_ok = matches!(get("name"), Some(Value::Str(s)) if *s == *src.name);
        if !id_ok || !name_ok {
            return Err("manifest mismatch".to_string());
        }
    }
    let handler = |k: &str| -> Option<Handler> {
        named
            .iter()
            .find(|(name, ..)| name == k)
            .map(|(_, ns, f)| Handler::Named(ns.clone(), f.clone()))
            .or_else(|| get(k).map(Handler::Value))
    };
    let (Some(init), Some(update), Some(view_fn)) =
        (handler("init"), handler("update"), handler("view"))
    else {
        return Err("no :init/:update/:view".to_string());
    };
    let raw_keys = match get("input") {
        Some(Value::Set(s)) => s.items().iter().any(|v| kw(v) == Some("raw")),
        _ => false,
    };
    let saves = Saves::declare(get("store").as_ref())?;
    let uses = |what: &str| match get("uses") {
        Some(Value::Set(s)) => s.items().iter().any(|v| kw(v) == Some(what)),
        _ => false,
    };
    let (uses_eval, uses_io, uses_link) = (uses("eval"), uses("io"), uses("link"));
    let uses_host = HostUses {
        serial: uses("serial"),
        file: uses("file"),
        tool: uses("tool"),
        sign: uses("sign"),
    };
    let stretch = match get("screen") {
        None => false,
        Some(v) if kw(&v) == Some("stretch") => true,
        Some(_) => return Err(":screen is :stretch, or absent for a 128x64 app".to_string()),
    };
    let keys = DeclaredKeys::read(get("keys").as_ref(), get("tap").as_ref())?.map(Rc::new);
    let parts = parts_of(get("parts").as_ref())?;
    Ok(Prepared {
        keys,
        parts,
        stretch,
        uses_eval,
        uses_io,
        uses_link,
        uses_host,
        saves,
        init,
        update,
        view_fn,
        subs: handler("subs"),
        raw_keys,
        player: handler("demo"),
        player_every: match get("demo-every") {
            Some(Value::Int(n)) => n.clamp(DEMO_EVERY_MS as i64, 10_000) as u64,
            _ => DEMO_EVERY_MS,
        },
    })
}

/// `:parts` (CADR-0306): absent, or a set of keywords naming add-on parts (`#{:lis3dh}`). The ids
/// are not checked against a list: a target that does not know one ignores it.
fn parts_of(v: Option<&Value>) -> Result<Vec<String>, String> {
    let bad = || ":parts is a set of part ids, like #{:lis3dh}".to_string();
    match v {
        None => Ok(Vec::new()),
        Some(Value::Set(s)) => {
            let mut ids = s
                .items()
                .iter()
                .map(|v| kw(v).map(str::to_string).ok_or_else(bad))
                .collect::<Result<Vec<_>, _>>()?;
            ids.sort();
            Ok(ids)
        }
        Some(_) => Err(bad()),
    }
}

impl ClojureApp {
    /// Stop the demo and let go of the key its player holds.
    fn end_demo(&mut self, svc: &mut dyn Services) {
        let held = match self.st.as_mut().and_then(|s| s.demo.take()) {
            Some(d) => d.held,
            None => return,
        };
        if let Some(k) = held {
            self.send(event("key/up", Some(Value::keyword(&k))), svc);
        }
    }

    /// Ask the demo's player, when it is due. The host starts, resumes and restarts the game: it
    /// clicks on `:state` `:ready` and `:paused` at once, and on `:dead` after a rest. Else the
    /// player gets the model and `{:now ms :rand 0-999 :late model}` and returns the key to hold
    /// (`:k/d8`), `:click`, or nil (let go). A player that fails ends the demo, not the app.
    fn play_demo(&mut self, svc: &mut dyn Services) {
        let now = svc.now_ms();
        let Some(st) = self.st.as_mut() else {
            return;
        };
        let every = st.player_every;
        let (Some(d), Some(player)) = (st.demo.as_mut(), st.player.as_ref()) else {
            return;
        };
        let state = map_get(&st.model, "state");
        if d.state != state {
            let first = d.state.is_none();
            d.state = state.clone();
            if !first {
                d.at = now + every;
                d.seen.clear();
                if let Some(k) = d.held.take() {
                    self.send(event("key/up", Some(Value::keyword(&k))), svc);
                }
                return;
            }
        }
        if now < d.at {
            return;
        }
        d.at = now + every;
        let click = match state.as_ref().and_then(kw) {
            Some("ready" | "paused") => true,
            Some("dead") => now >= *d.over_at.get_or_insert(now) + DEMO_REST_MS,
            _ => {
                d.over_at = None;
                false
            }
        };
        let over = click || d.over_at.is_some();
        let want = if over {
            d.seen.clear();
            click.then(|| "click".to_string())
        } else {
            d.seen.push(st.model.clone());
            if d.seen.len() > DEMO_LATE + 1 {
                d.seen.remove(0);
            }
            d.seed = d.seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let kv = |k: &str, v: Value| (Value::keyword(k), v);
            let cx = Value::map(vec![
                kv("now", Value::Int(now as i64)),
                kv("rand", Value::Int(i64::from((d.seed >> 16) % 1000))),
                kv("late", d.seen[0].clone()),
            ])
            .unwrap_or(Value::Nil);
            match call(&self.src, &st.env, &st.budget, player, vec![st.model.clone(), cx]) {
                Ok(Value::Nil) => None,
                // A player presses only what the app says it uses (CADR-0114 decision 6).
                Ok(v) if self.keys.as_ref().is_some_and(|d| match kw(&v) {
                    Some("click") => !d.has_click(),
                    Some(k) if k.starts_with("k/") => !d.has_name(k),
                    _ => false,
                }) =>
                {
                    return self.end_demo(svc);
                }
                Ok(v) if kw(&v).is_some() => kw(&v).map(ToString::to_string),
                _ => return self.end_demo(svc),
            }
        };
        let click = want.as_deref() == Some("click");
        let key = want.filter(|w| w.starts_with("k/"));
        let Some(d) = self.st.as_mut().and_then(|s| s.demo.as_mut()) else {
            return;
        };
        if d.held != key {
            let was = core::mem::replace(&mut d.held, key.clone());
            if let Some(k) = was {
                self.send(event("key/up", Some(Value::keyword(&k))), svc);
            }
            if let Some(k) = key {
                self.send(event("key", Some(Value::keyword(&k))), svc);
            }
        }
        if click {
            if let Some(d) = self.st.as_mut().and_then(|s| s.demo.as_mut()) {
                d.over_at = None;
            }
            self.send(event("wheel/click", None), svc);
        }
    }

    fn tick_events(&mut self, svc: &mut dyn Services) {
        let Some(st) = self.st.as_mut() else {
            return;
        };
        // The app waits while its instructions show (CADR-0091).
        if st.help.open {
            return;
        }
        if self.saves.has_refused()
            && let Some(e) = self.saves.take_refused()
        {
            self.deliver(e, svc);
        }
        // The results of `:init`'s effects, and what came over the link.
        self.deliver_io(svc);
        let Some(st) = self.st.as_mut() else {
            return;
        };
        let now = svc.now_ms();
        if st.timer_at.is_some_and(|t| t <= now) {
            st.timer_fired = st.timer_at.take();
            self.send(event("timer", None), svc);
        }
        let Some(st) = self.st.as_mut() else {
            return;
        };
        if let (Some(at), f) = (st.next_frame_at, st.frames)
            && f > 0
            && at <= now
        {
            // At most one `[:frame]` per tick; the frame clock skips missed periods.
            let period = 1000 / f as u64;
            let mut next = at + period;
            if next <= now {
                next = now + period;
            }
            st.next_frame_at = Some(next);
            self.send(event("frame", None), svc);
        }
        self.play_demo(svc);
    }

    /// `:view` and `:subs` after the model changed.
    fn refresh(&mut self, now: u64) {
        if self.view_waits {
            self.view_due = true;
        } else {
            self.draw_view();
        }
        if self.error.is_none() {
            self.read_subs(now);
        }
    }

    /// `:view` of the model as it is now.
    fn draw_view(&mut self) {
        self.view_due = false;
        let screen = self.screen_map();
        let boxed = self.box_at();
        let Some(st) = self.st.as_mut() else {
            return;
        };
        let r = call(
            &self.src, &st.env,
            &st.budget,
            &st.view_fn,
            vec![st.model.clone(), screen],
        );
        // Only the Calculator may give a map.
        let r = match r {
            Ok(m @ Value::Map(_)) if self.src.id == AppId::CALCULATOR => {
                if self.calc.as_ref().is_some_and(|c| c.is_from(&m)) {
                    Ok(Vec::new())
                } else {
                    CalcView::read(&m, self.calc.as_ref()).map(|c| {
                        self.calc = Some(c);
                        Vec::new()
                    })
                }
            }
            r => {
                self.calc = r.is_err().then(|| self.calc.take()).flatten();
                match boxed {
                    None => r.and_then(|v| flatten(&v)),
                    Some(at) => r.and_then(|v| flatten_boxed(&v, at, BOXED_SCREEN, self.src.screen)),
                }
            }
        };
        let view = match r {
            Ok(v) => v,
            Err(e) => return self.fail(&e),
        };
        st.view = view;
    }

    /// `:subs` of the model as it is now.
    fn read_subs(&mut self, now: u64) {
        let Some(st) = self.st.as_mut() else {
            return;
        };
        let (frames, timer) = match st.subs.clone() {
            None => (0, None),
            Some(f) => match call(&self.src, &st.env, &st.budget, &f, vec![st.model.clone()]) {
                Ok(m) => {
                    let frames = match map_get(&m, "frames") {
                        None | Some(Value::Nil) => 0,
                        Some(Value::Int(n)) if (0..=MAX_FRAMES as i64).contains(&n) => n as u32,
                        Some(_) => return self.fail(":frames is 0 to 20"),
                    };
                    let timer = match map_get(&m, "timer") {
                        Some(Value::Int(t)) if t >= 0 => Some(t as u64),
                        _ => None,
                    };
                    (frames, timer)
                }
                Err(e) => return self.fail(&e),
            },
        };
        let Some(st) = self.st.as_mut() else {
            return;
        };
        st.timer_at = timer.filter(|t| Some(*t) != st.timer_fired);
        if frames == 0 {
            st.next_frame_at = None;
        } else if st.frames != frames || st.next_frame_at.is_none() {
            st.next_frame_at = Some(now + 1000 / frames as u64);
        }
        st.frames = frames;
    }

    /// The running app's model, for playtest bots that read the game state
    /// (`calc-sim/tests/playability.rs`). `None` before launch or after an error.
    pub fn model(&self) -> Option<&Value> {
        self.st.as_ref().map(|s| &s.model)
    }

    /// Call the function in var `ns/name` of the running app with `args`, under the app's step
    /// budget: a playtest runs a game's pure functions (its `tick`, its `hop`) on a copy of the
    /// model, to ask what would happen.
    pub fn call_var(&self, var: &str, args: Vec<Value>) -> Result<Value, String> {
        let st = self.st.as_ref().ok_or("the app is not running")?;
        let (ns, name) = var.split_once('/').ok_or("a var is ns/name")?;
        let v = st
            .env
            .find_ns(ns)
            .and_then(|n| n.vars.borrow().get(name).cloned())
            .ok_or_else(|| format!("no {var}"))?;
        let f = v.root.borrow().clone().ok_or("unbound")?;
        call(&self.src, &st.env, &st.budget, &Handler::Value(f), args)
            .map_err(|e| e.replace(AT, ", at "))
    }

    /// The value of `key` (no colon) in a map value, for playtest bots.
    pub fn get(m: &Value, key: &str) -> Option<Value> {
        map_get(m, key)
    }

    /// A live edit (`docs/design/game-macros.md`): evaluate `text` (whole files or single forms)
    /// in the running app's environment, then call `:view` and `:subs` again. The model is kept;
    /// the next event runs the new handlers, because handlers are found by name on every call.
    pub fn live_eval(&mut self, text: &str, svc: &mut dyn Services) -> Result<(), String> {
        let now = svc.now_ms();
        self.read_host(svc);
        let st = self.st.as_mut().ok_or("the app is not running")?;
        let mut ignored = Named::new();
        let back = st.env.current_ns();
        st.env.set_edited();
        // A fresh step budget and heap ceiling, as for a handler call.
        crate::mem::rearm();
        st.budget.set(0);
        // Macros expand on the host (CADR-0074), with those of the earlier edits (CADR-0171). Only
        // once an edit has a macro: the expander keeps every definition it is shown before its
        // first macro, and an app edited a thousand times would keep them all.
        let expanded;
        let text = if st.macros.knows_macros() || text.contains("defmacro") {
            expanded = crate::expand::expand_source_with(&mut st.macros, text)?;
            expanded.as_str()
        } else {
            text
        };
        // An edit may name a library helper the app did not use before.
        // A library load evaluates its `ns` form, so the edit runs in the app's namespace again.
        let r = load_libs(&st.env, &mut st.shake, &[text], &mut ignored).and_then(|()| {
            st.env.set_current_ns(back.clone());
            eval_file(&st.env, text, &mut ignored, &mut st.shake.names)
        });
        st.env.set_current_ns(back);
        // The edit's names live on in its code; the table would only hold memory (as in `load`).
        st.shake.names = BTreeSet::new();
        r?;
        self.refresh(now);
        match &self.error {
            Some(_) => Err(self.error_text.clone()),
            None => Ok(()),
        }
    }

    /// Queue the `:eval` effects of a call, for `take_eval`.
    fn ask(&mut self, fx: &Value) {
        for e in items(fx).unwrap_or(&[]) {
            let Some([tag, rest @ ..]) = items(e) else {
                continue;
            };
            let Some(tag @ ("eval/start" | "eval/cancel")) = kw(tag) else {
                continue;
            };
            let req = match (tag, rest) {
                ("eval/start", [Value::Int(id), Value::Str(src), opts @ ..]) if opts.len() <= 1 => {
                    let bind = opts.first().and_then(|o| map_get(o, "bind?"));
                    Some(EvalRequest::Start {
                        id: *id,
                        src: src.to_string(),
                        bind: !matches!(bind, Some(Value::Bool(false) | Value::Nil)),
                    })
                }
                ("eval/cancel", [Value::Int(id)]) => Some(EvalRequest::Cancel { id: *id }),
                _ => None,
            };
            match req {
                _ if !self.uses_eval => self.saves.note(format!(":{tag}: no :uses #{{:eval}}")),
                Some(r) => self.asks.push_back(r),
                None => self.saves.note(format!(":{tag}: wrong arguments")),
            }
        }
    }

    /// Commit the store effects of a call. False if making a value whole failed, which is the app's
    /// error.
    fn save(&mut self, fx: &Value, svc: &mut dyn Services) -> bool {
        let Some(st) = self.st.as_ref() else {
            return true;
        };
        match self.saves.writes(&mut Cx::new(&st.env), fx) {
            Ok(Some(w)) if !w.is_empty() => {
                self.saves.commit(self.src.id.as_str(), w, true, svc);
                true
            }
            Ok(_) => true,
            Err(e) => {
                self.fail(&err_text(e));
                false
            }
        }
    }

    /// Give the app one event. A refused save that waits comes first (`docs/design/clojure-apps.md`
    /// §3.9). An app that failed has its carried writes tried once more.
    fn send(&mut self, event: Value, svc: &mut dyn Services) {
        if let Some(e) = self.saves.take_refused() {
            self.deliver(e, svc);
        }
        self.deliver(event, svc);
        self.deliver_io(svc);
    }

    /// Give the app the results of its `:io/` effects, each in an update of its own. At most
    /// `MAX_IO` effects run per update, so this ends.
    fn deliver_io(&mut self, svc: &mut dyn Services) {
        self.poll_link();
        if self.release_due {
            self.release_host(svc);
        }
        self.poll_host(svc);
        for _ in 0..MAX_IO {
            let Some(e) = self.host_events.pop_front().or_else(|| self.from_host.pop_front()) else {
                return;
            };
            self.deliver(e, svc);
        }
        // The rest come at the next tick.
    }

    /// Take the link, if this app links and has not failed.
    fn open_link(&mut self) {
        if let Some(l) = self.link.as_ref().filter(|_| self.uses_link && self.error.is_none()) {
            l.open(self.src.id.as_str());
        }
    }

    /// Send the `[:link/send v]` effects of a call (CADR-0182 decision 1); a refused one is told to the
    /// app as `[:link/refused v reason]`.
    fn link_send(&mut self, fx: &Value, now: u64) {
        use crate::link::Refused;
        for e in items(fx).unwrap_or(&[]) {
            let Some([tag, rest @ ..]) = items(e) else {
                continue;
            };
            if kw(tag) != Some("link/send") {
                continue;
            }
            let [v] = rest else {
                self.saves.note(":link/send: wrong arguments".to_string());
                continue;
            };
            if !self.uses_link {
                self.saves.note(":link/send: no :uses #{:link}".to_string());
                continue;
            }
            let r = match &self.link {
                None => Err(Refused::Down),
                Some(_) if !link_value(v, 0) => Err(Refused::TooBig),
                Some(l) => l.send(crate::printer::print(v).into_bytes(), now),
            };
            if let Err(why) = r {
                // Never dropped: one for each send the app made, and the libraries count on each.
                let ev = vec![Value::keyword_static("link/refused"), v.clone(), Value::keyword(why.reason())];
                self.host_events.push_back(Value::vector(ev).unwrap_or(Value::Nil));
            }
        }
    }

    /// What came over the link, as the app's events.
    fn poll_link(&mut self) {
        use crate::link::Heard;
        let (Some(l), Some(st)) = (self.link.as_ref(), self.st.as_ref()) else {
            return;
        };
        // What the app has not taken stays in the link, which goes down rather than grow (CADR-0182).
        while self.host_events.len() < MAX_IO_WAITING
            && let Some(h) = l.take_heard()
        {
            let ev = match h {
                Heard::Up(role) => event("link/up", Some(Value::keyword(role.keyword()))),
                Heard::Down => event("link/down", None),
                Heard::Data(bytes) => {
                    // The other side printed it; a value this side cannot read is not one of the shapes.
                    let text = core::str::from_utf8(&bytes).unwrap_or("");
                    let v = crate::reader::read_first(text)
                        .ok()
                        .and_then(|f| crate::forms::quote_charged(&mut Cx::new(&st.env), &f).ok());
                    match v {
                        Some(v) if link_value(&v, 0) => event("link/recv", Some(v)),
                        _ => continue,
                    }
                }
            };
            self.host_events.push_back(ev);
        }
    }

    /// Run the `:io/` effects of a call, each with one `Services::io` (CADR-0137 decision 4), and
    /// queue their results.
    fn io(&mut self, fx: &Value, svc: &mut dyn Services) {
        let mut ran = 0;
        for e in items(fx).unwrap_or(&[]) {
            let Some([tag, rest @ ..]) = items(e) else {
                continue;
            };
            let Some(name) = kw(tag).and_then(|t| t.strip_prefix("io/")) else {
                continue;
            };
            if !self.uses_io {
                self.saves.note(format!(":io/{name}: no :uses #{{:io}}"));
                continue;
            }
            if ran == MAX_IO {
                self.saves.note(format!(":io/{name}: over {MAX_IO} :io effects in one update"));
                continue;
            }
            ran += 1;
            match io_effect(name, rest, svc) {
                Some(Some(_)) if self.host_events.len() >= MAX_IO_WAITING => {
                    self.saves.note(format!(":io/{name}: over {MAX_IO_WAITING} results waiting"));
                }
                Some(Some(ev)) => self.host_events.push_back(ev),
                Some(None) => {}
                None => self.saves.note(format!(":io/{name}: wrong arguments")),
            }
        }
    }

    /// Run the effects of a call that reach a hosted target's capabilities, each with one
    /// `Services::host` (CADR-0215, CONTRACTS §20.12), and queue their results.
    fn host_fx(&mut self, fx: &Value, svc: &mut dyn Services) {
        let mut ran = 0;
        for e in items(fx).unwrap_or(&[]) {
            let Some([tag, rest @ ..]) = items(e) else {
                continue;
            };
            let Some(name) = kw(tag) else {
                continue;
            };
            let (cap, declared) = match name.split('/').next() {
                Some("serial") => ("serial", self.uses_host.serial),
                Some("file") => ("file", self.uses_host.file),
                Some("tool") => ("tool", self.uses_host.tool),
                Some("sign" | "sha256") => ("sign", self.uses_host.sign),
                _ => continue,
            };
            if !declared {
                self.saves.note(format!(":{name}: no :uses #{{:{cap}}}"));
                continue;
            }
            if ran == MAX_IO {
                self.saves.note(format!(":{name}: over {MAX_IO} host effects in one update"));
                continue;
            }
            ran += 1;
            match self.host_effect(name, rest, svc) {
                Some(Some(_)) if self.from_host.len() >= MAX_IO_WAITING => {
                    self.saves.note(format!(":{name}: over {MAX_IO_WAITING} results waiting"));
                }
                Some(Some(ev)) => self.from_host.push_back(ev),
                Some(None) => {}
                None => self.saves.note(format!(":{name}: wrong arguments")),
            }
        }
    }

    /// One host effect as one `Services::host` call. `None`: malformed. `Some(None)`: done,
    /// nothing to say. `Some(Some(event))`: its result.
    fn host_effect(
        &mut self,
        name: &str,
        args: &[Value],
        svc: &mut dyn Services,
    ) -> Option<Option<Value>> {
        use crate::services::{HOST_MAX_BYTES, HostDone, HostError, HostOp};
        let text = |v: &Value| match v {
            Value::Str(s) if s.len() <= HOST_MAX_BYTES => Some(s.to_string()),
            _ => None,
        };
        let src = self.src.clone();
        let app = src.id.as_str();
        let ev = |kind: &str, tag: &Value, v: Value| {
            Value::vector(vec![Value::keyword(kind), tag.clone(), v]).unwrap_or(Value::Nil)
        };
        let err = |cap: &str, tag: &Value, e: HostError| {
            Value::vector(vec![
                Value::keyword(&format!("{cap}/error")),
                tag.clone(),
                Value::keyword(e.reason()),
            ])
            .unwrap_or(Value::Nil)
        };
        Some(match (name, args) {
            ("serial/open", [tag, port]) => {
                let port = host_name(port)?;
                // The tag's old port, or the port's old tag, is closed first: one each way.
                let old: Vec<String> = self
                    .serial_tags
                    .iter()
                    .filter(|(p, t)| *p == port || t == tag)
                    .map(|(p, _)| p.clone())
                    .collect();
                self.serial_tags.retain(|(p, t)| *p != port && t != tag);
                for p in old {
                    let _ = svc.host(HostOp::SerialClose { app, port: &p });
                }
                match svc.host(HostOp::SerialOpen { app, port: &port }) {
                    Err(e) => Some(err("serial", tag, e)),
                    Ok(_) => {
                        self.serial_tags.push((port, tag.clone()));
                        None
                    }
                }
            }
            ("serial/send", [tag, line]) => {
                let line = text(line).filter(|l| !l.contains(['\n', '\r']))?;
                let Some((port, _)) = self.serial_tags.iter().find(|(_, t)| t == tag) else {
                    return Some(Some(err("serial", tag, HostError::NoSuch)));
                };
                let port = port.clone();
                svc.host(HostOp::SerialSend { app, port: &port, line: &line })
                    .err()
                    .map(|e| err("serial", tag, e))
            }
            ("serial/close", [tag]) => {
                let Some(i) = self.serial_tags.iter().position(|(_, t)| t == tag) else {
                    return Some(Some(err("serial", tag, HostError::NoSuch)));
                };
                let (port, _) = self.serial_tags.remove(i);
                svc.host(HostOp::SerialClose { app, port: &port })
                    .err()
                    .map(|e| err("serial", tag, e))
            }
            ("file/append", [tag, file, line]) => {
                let (file, line) = (file_name(file)?, text(line)?);
                let op = HostOp::FileAppend { app, name: &file, line: &line };
                svc.host(op).err().map(|e| err("file", tag, e))
            }
            ("file/read", [tag, file]) => {
                let file = file_name(file)?;
                Some(match svc.host(HostOp::FileRead { app, name: &file }) {
                    Err(e) => err("file", tag, e),
                    Ok(HostDone::Data(b)) => match String::from_utf8(b) {
                        Ok(t) if t.len() <= HOST_MAX_BYTES => ev("file/data", tag, Value::string(&t)),
                        _ => err("file", tag, HostError::Failed),
                    },
                    Ok(_) => ev("file/data", tag, Value::string("")),
                })
            }
            ("file/export", [tag, file]) => {
                let file = file_name(file)?;
                Some(match svc.host(HostOp::FileExport { app, name: &file }) {
                    Err(e) => err("file", tag, e),
                    Ok(_) => event_of("file/done", tag),
                })
            }
            ("tool/run", [tag, tool, opts @ ..]) if opts.len() <= 1 => {
                let tool = host_name(tool)?;
                let mut pairs: Vec<(String, String)> = Vec::new();
                if let Some(m) = opts.first() {
                    let Value::Map(m) = m else { return None };
                    if m.entries().len() > MAX_TOOL_ARGS {
                        return None;
                    }
                    for (k, v) in m.entries() {
                        let k = host_name(k)?;
                        let v = match v {
                            Value::Str(s) => token(s)?,
                            Value::Int(n) => format!("{n}"),
                            Value::Keyword(_) => host_name(v)?,
                            _ => return None,
                        };
                        pairs.push((k, v));
                    }
                }
                if self.tool_jobs.len() >= MAX_TOOL_JOBS {
                    return Some(Some(err("tool", tag, HostError::Busy)));
                }
                let refs: Vec<(&str, &str)> =
                    pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                match svc.host(HostOp::ToolRun { app, tool: &tool, args: &refs }) {
                    Err(e) => Some(err("tool", tag, e)),
                    Ok(HostDone::Started(job)) => {
                        self.tool_jobs.retain(|(j, _)| *j != job);
                        self.tool_jobs.push((job, tag.clone()));
                        None
                    }
                    Ok(_) => Some(tool_done(tag, true, "", None)),
                }
            }
            ("sign" | "sha256", [tag, what]) => {
                let what = text(what)?;
                let op = if name == "sign" {
                    HostOp::Sign { app, bytes: what.as_bytes() }
                } else {
                    HostOp::Sha256 { bytes: what.as_bytes() }
                };
                Some(match svc.host(op) {
                    Err(e) => err("sign", tag, e),
                    Ok(HostDone::Data(b)) => ev("sign/done", tag, Value::string(&hex(&b))),
                    Ok(_) => err("sign", tag, HostError::Failed),
                })
            }
            _ => return None,
        })
    }

    /// What the hosted target has said since the last tick, as the app's events: serial lines on
    /// the ports it opened, and the ends of the tools it ran.
    fn poll_host(&mut self, svc: &mut dyn Services) {
        use crate::services::HostEvent;
        let u = self.uses_host;
        if !(u.serial || u.tool) || !self.front || self.error.is_some() || self.st.is_none() {
            return;
        }
        let src = self.src.clone();
        // What the app has not taken stays with the host.
        while self.from_host.len() < MAX_IO_WAITING
            && let Some(h) = svc.host_poll(src.id.as_str())
        {
            let tag_of = |tags: &[(String, Value)], port: &str| {
                tags.iter().find(|(p, _)| p == port).map(|(_, t)| t.clone())
            };
            let ev = match h {
                HostEvent::SerialLine { port, line } => {
                    let Some(tag) = tag_of(&self.serial_tags, &port) else { continue };
                    let line: String = line.chars().take(HOST_LINE_CHARS).collect();
                    Value::vector(vec![Value::keyword_static("serial/line"), tag, Value::string(&line)])
                        .unwrap_or(Value::Nil)
                }
                HostEvent::SerialError { port, error } => {
                    let Some(tag) = tag_of(&self.serial_tags, &port) else { continue };
                    let v = vec![Value::keyword_static("serial/error"), tag, Value::keyword(error.reason())];
                    Value::vector(v).unwrap_or(Value::Nil)
                }
                HostEvent::ToolDone { job, ok, out, code } => {
                    let Some(i) = self.tool_jobs.iter().position(|(j, _)| *j == job) else {
                        continue;
                    };
                    let (_, tag) = self.tool_jobs.remove(i);
                    let out: String = out.chars().take(HOST_LINE_CHARS).collect();
                    tool_done(&tag, ok, &out, code.as_deref())
                }
            };
            self.from_host.push_back(ev);
        }
    }

    /// Tell the host to close this app's ports and forget its tools and events.
    fn release_host(&mut self, svc: &mut dyn Services) {
        self.release_due = false;
        if self.uses_host != HostUses::default() {
            let _ = svc.host(crate::services::HostOp::Release { app: self.src.id.as_str() });
        }
    }

    fn deliver(&mut self, event: Value, svc: &mut dyn Services) {
        self.send_one(event, svc);
        if self.error.is_some() {
            let id = self.src.id;
            self.saves.retry(id.as_str(), svc);
            self.saves.end();
        }
    }

    /// `:update`, then `:view` and `:subs`.
    fn send_one(&mut self, event: Value, svc: &mut dyn Services) {
        if self.error.is_some() || self.st.is_none() {
            return;
        }
        let now = svc.now_ms();
        self.read_host(svc);
        let cx = self.cx(now, svc.today(), None);
        let Some(st) = self.st.as_mut() else {
            return;
        };
        st.env.stir(now);
        let out = call(
            &self.src, &st.env,
            &st.budget,
            &st.update,
            vec![st.model.clone(), event, cx],
        );
        match out.map(|v| model_of(&v)) {
            Ok(Some((m, fx))) => {
                st.model = m;
                if !self.save(&fx, svc) {
                    return;
                }
                self.ask(&fx);
                self.io(&fx, svc);
                self.host_fx(&fx, svc);
                self.link_send(&fx, now);
                let sound = if has_sound() { sounds_of(&fx) } else { Sounds::default() };
                if sound.song.is_some() {
                    self.sound.song = sound.song;
                }
                if sound.sfx.is_some() {
                    self.sound.sfx = sound.sfx;
                }
            }
            Ok(None) => return self.fail(":update: not [model effects]"),
            Err(e) => return self.fail(&e),
        }
        self.refresh(now);
    }
}

/// A value of the link's wire form (CADR-0182 decision 2): nil, booleans, integers, strings, keywords,
/// and vectors and maps of these, nested at most 16 deep.
fn link_value(v: &Value, depth: u32) -> bool {
    if depth > 16 {
        return false;
    }
    match v {
        Value::Nil | Value::Bool(_) | Value::Int(_) | Value::Str(_) => true,
        // One the reader reads back as it is: `(keyword "a b")` would not.
        Value::Keyword(k) => {
            !k.is_empty()
                && k.chars().all(|c| c.is_alphanumeric() || "-_?!*+./<>=$&%'".contains(c))
        }
        Value::Vector(_) => items(v).is_some_and(|all| all.iter().all(|x| link_value(x, depth + 1))),
        Value::Map(m) => m
            .entries()
            .iter()
            .all(|(k, x)| link_value(k, depth + 1) && link_value(x, depth + 1)),
        _ => false,
    }
}

/// The `:io/` effects run in one update, at most.
const MAX_IO: usize = 16;
/// The results that wait for the app, at most: an app whose results ask for more does not grow it.
const MAX_IO_WAITING: usize = 32;

/// One `:io/` effect as one `Services::io` call. `None`: malformed. `Some(None)`: done, nothing to
/// say. `Some(Some(event))`: `[:io/data tag value]` or `[:io/error tag reason]`. An effect with no
/// tag uses its pin as the tag (`[:io/write 35 1]` fails as `[:io/error 35 :bad-pin]`), and
/// `:io/uart` uses `:io/uart`.
fn io_effect(name: &str, args: &[Value], svc: &mut dyn Services) -> Option<Option<Value>> {
    use crate::services::{IO_MAX_TRANSFER, IoOp, PinMode};
    let pin = |v: &Value| match v {
        Value::Int(n) => u8::try_from(*n).ok(),
        _ => None,
    };
    let int = |v: &Value| match v {
        Value::Int(n) => Some(*n),
        _ => None,
    };
    let mut buf = [0u8; IO_MAX_TRANSFER];
    let (tag, op, read) = match (name, args) {
        ("pin", [p, mode]) => {
            let mode = match kw(mode)? {
                "in" => PinMode::In,
                "up" => PinMode::Up,
                "down" => PinMode::Down,
                "out" => PinMode::Out,
                "adc" => PinMode::Adc,
                _ => return None,
            };
            (p.clone(), IoOp::Pin { pin: pin(p)?, mode }, 0)
        }
        ("write", [p, level]) => {
            let high = match level {
                Value::Int(0) | Value::Bool(false) => false,
                Value::Int(1) | Value::Bool(true) => true,
                _ => return None,
            };
            (p.clone(), IoOp::Write { pin: pin(p)?, high }, 0)
        }
        ("pwm", [p, hz, permille]) => {
            let hz = u32::try_from(int(hz)?).ok()?;
            let permille = u16::try_from(int(permille)?).ok().filter(|m| *m <= 1000)?;
            let op = IoOp::Pwm { pin: pin(p)?, hz, permille };
            (p.clone(), op, 0)
        }
        ("read", [tag, p]) => (tag.clone(), IoOp::Read { pin: pin(p)? }, 2),
        ("i2c", [tag, addr, out, n]) => {
            let addr = u8::try_from(int(addr)?).ok().filter(|a| *a < 0x80)?;
            let n = usize::try_from(int(n)?).ok()?;
            let sent = io_bytes(out, &mut buf)?;
            if n > IO_MAX_TRANSFER - sent {
                return Some(Some(io_error(tag, crate::services::IoError::BadArg)));
            }
            let (out, back) = buf.split_at_mut(sent);
            let op = IoOp::I2c { addr, out };
            let r = svc.io(op, &mut back[..n]);
            return Some(Some(io_result(tag, r.map(|k| &back[..k.min(back.len())]))));
        }
        ("spi", [tag, out, opts @ ..]) if opts.len() <= 1 => {
            let opt = |k: &str| opts.first().and_then(|o| map_get(o, k));
            let hz = match opt("hz") {
                None => 1_000_000,
                Some(v) => u32::try_from(int(&v)?).ok()?,
            };
            let mode = match opt("mode") {
                None => 0,
                Some(v) => u8::try_from(int(&v)?).ok().filter(|m| *m < 4)?,
            };
            let sent = io_bytes(out, &mut buf[..IO_MAX_TRANSFER / 2])?;
            let (out, back) = buf.split_at_mut(sent);
            let r = svc.io(IoOp::Spi { out, hz, mode }, &mut back[..sent]);
            return Some(Some(io_result(tag, r.map(|k| &back[..k.min(back.len())]))));
        }
        ("uart", [out]) => {
            let sent = io_bytes(out, &mut buf)?;
            let r = svc.io(IoOp::Uart { out: &buf[..sent] }, &mut []);
            return Some(r.err().map(|e| io_error(&Value::keyword_static("io/uart"), e)));
        }
        _ => return None,
    };
    let r = svc.io(op, &mut buf[..read]);
    Some(match r {
        Err(e) => Some(io_error(&tag, e)),
        Ok(_) if read == 0 => None,
        Ok(k) => {
            let mut v = [0u8; 2];
            v[..k.min(2)].copy_from_slice(&buf[..k.min(2)]);
            Some(io_data(&tag, Value::Int(u16::from_le_bytes(v) as i64)))
        }
    })
}

/// The bytes of a vector of 0..=255, into `buf`; their number. `None`: not bytes, or too many.
fn io_bytes(v: &Value, buf: &mut [u8]) -> Option<usize> {
    let all = match v {
        Value::Nil => &[][..],
        _ => items(v)?,
    };
    if all.len() > buf.len() {
        return None;
    }
    for (b, v) in buf.iter_mut().zip(all) {
        *b = match v {
            Value::Int(n) => u8::try_from(*n).ok()?,
            _ => return None,
        };
    }
    Some(all.len())
}

fn io_result(tag: &Value, r: Result<&[u8], crate::services::IoError>) -> Value {
    match r {
        Err(e) => io_error(tag, e),
        Ok(b) => {
            let v = Value::vector(b.iter().map(|x| Value::Int(*x as i64)).collect());
            io_data(tag, v.unwrap_or(Value::Nil))
        }
    }
}

fn io_data(tag: &Value, value: Value) -> Value {
    Value::vector(vec![Value::keyword_static("io/data"), tag.clone(), value]).unwrap_or(Value::Nil)
}

fn io_error(tag: &Value, e: crate::services::IoError) -> Value {
    let v = vec![Value::keyword_static("io/error"), tag.clone(), Value::keyword(e.reason())];
    Value::vector(v).unwrap_or(Value::Nil)
}

/// The longest serial line or tool output an app is given, in characters (CADR-0215).
const HOST_LINE_CHARS: usize = 4096;
/// The options one `:tool/run` may give, at most.
const MAX_TOOL_ARGS: usize = 8;
/// The tools one app may have running at once; more are `:busy`.
const MAX_TOOL_JOBS: usize = 8;

/// A tool option's string value: letters, digits and `-_.:`, at most 64 bytes, not starting with
/// a dot. No path, no space, nothing a shell would read.
fn token(s: &str) -> Option<String> {
    let ok = !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('.')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c));
    ok.then(|| s.to_string())
}

/// A name from the host's tables (`:unit`, `:flash`): a keyword, at most 32 bytes.
fn host_name(v: &Value) -> Option<String> {
    kw(v).filter(|k| !k.is_empty() && k.len() <= 32).map(|k| k.to_string())
}

/// A file name in the app's own folder: one plain part, at most 64 bytes, letters, digits and
/// `-_.`, not starting with a dot (no path, no `..`, no hidden file).
fn file_name(v: &Value) -> Option<String> {
    let Value::Str(s) = v else { return None };
    let ok = !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('.')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    ok.then(|| s.to_string())
}

fn hex(b: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    b.iter()
        .flat_map(|x| [D[(x >> 4) as usize] as char, D[(x & 15) as usize] as char])
        .collect()
}

fn event_of(kind: &str, tag: &Value) -> Value {
    Value::vector(vec![Value::keyword(kind), tag.clone()]).unwrap_or(Value::Nil)
}

/// `[:tool/done tag {:ok bool :out "..." :code "F3-01"}]`, `:code` only when given.
fn tool_done(tag: &Value, ok: bool, out: &str, code: Option<&str>) -> Value {
    let mut m = vec![
        (Value::keyword_static("ok"), Value::Bool(ok)),
        (Value::keyword_static("out"), Value::string(out)),
    ];
    if let Some(c) = code {
        m.push((Value::keyword_static("code"), Value::string(c)));
    }
    let m = Value::map(m).unwrap_or(Value::Nil);
    Value::vector(vec![Value::keyword_static("tool/done"), tag.clone(), m]).unwrap_or(Value::Nil)
}

fn event(tag: &str, arg: Option<Value>) -> Value {
    let mut v = vec![Value::keyword(tag)];
    v.extend(arg);
    Value::vector(v).unwrap_or(Value::Nil)
}

/// The event name of a key (CADR-0066 Decision 5): the `Key` variant in lower case, `Digit(n)`
/// as `dn`, in the `k` namespace.
pub fn key_name(k: Key) -> String {
    let s = match k {
        Key::Digit(n) => return format!("k/d{n}"),
        Key::Shift => "shift",
        Key::C => "c",
        Key::Del => "del",
        Key::Mr => "mr",
        Key::MPlus => "mplus",
        Key::Sqrt => "sqrt",
        Key::Open => "open",
        Key::Close => "close",
        Key::Mul => "mul",
        Key::Div => "div",
        Key::Add => "add",
        Key::Sub => "sub",
        Key::Dot => "dot",
        Key::Spc => "spc",
        Key::Ans => "ans",
        Key::Eq => "eq",
    };
    format!("k/{s}")
}

impl App for ClojureApp {
    fn id(&self) -> AppId {
        self.src.id
    }
    fn name(&self) -> &str {
        &self.src.name
    }
    fn wheel_use(&self) -> WheelUse {
        WheelUse {
            turn: true,
            click: true,
            // The Calculator's `:input :double-click`; a game's click must not wait for a second.
            double_click: self.src.id == AppId::CALCULATOR,
        }
    }
    fn on_wheel(&mut self, ev: Wheel, side: Side, svc: &mut dyn Services) {
        if self.demo_on() {
            return self.end_demo(svc); // a person plays from here; this input only ends the demo
        }
        // The wheel is another input: SHIFT no longer waits for its C.
        self.shift = false;
        // On the instructions screen a click closes it and reaches the app; a turn waits.
        if self.help_open() {
            match ev {
                Wheel::Click => self.close_help(),
                _ => return,
            }
        }
        let e = match ev {
            Wheel::Turn(n) => vec![Value::keyword_static("wheel/turn"), Value::Int(n as i64)],
            Wheel::Click => vec![Value::keyword_static("wheel/click")],
            Wheel::DoubleClick => vec![Value::keyword_static("wheel/double-click")],
        };
        // The wheel that moved comes last (CADR-0106 decision 6).
        let mut e = e;
        e.push(Value::keyword(match side {
            Side::Left => "left",
            Side::Right => "right",
        }));
        self.send(Value::vector(e).unwrap_or(Value::Nil), svc);
    }
    fn on_mute(&mut self, svc: &mut dyn Services) {
        self.shift = false;
        self.read_host(svc);
    }
    fn on_key(&mut self, input: Input, svc: &mut dyn Services) {
        if self.demo_on() {
            return self.end_demo(svc); // a person plays from here; this input only ends the demo
        }
        // CADR-0091: SHIFT then C opens the instructions screen (SHIFT keeps the app off its
        // root, so the shell hands C over instead of leaving the app). On the screen C closes it,
        // and = closes it and reaches the app (it starts or resumes a game); other keys wait.
        match input {
            // The Calculator has no instructions; SHIFT C is its AC.
            _ if self.src.id == AppId::CALCULATOR => {}
            Input::Key(Key::Shift) | Input::KeyDown(Key::Shift) => self.shift = true,
            Input::Key(Key::C) if self.shift => {
                self.shift = false;
                return self.open_help(svc);
            }
            Input::Key(_) | Input::KeyDown(_) => self.shift = false,
            _ => {}
        }
        if self.help_open() {
            match input {
                Input::Key(Key::C) => return self.close_help(),
                // As a click, not as the key: every game starts and resumes on a click, and in
                // some = is a steering key (Paddle) or a flap, which does not resume a pause.
                Input::Key(Key::Eq) | Input::KeyDown(Key::Eq) => {
                    self.close_help();
                    // No wheel made this click, so it has no side (CADR-0106 decision 6).
                    return self.send(event("wheel/click", None), svc);
                }
                _ => return,
            }
        }
        // Typed text has none of the key rules (CONTRACTS §20.2).
        if let (Input::Text(c), true) = (input, self.uses_eval) {
            let mut b = [0; 4];
            let s = Value::string(c.encode_utf8(&mut b));
            return self.send(event("input/text", Some(s)), svc);
        }
        if !self.st.as_ref().is_some_and(|s| s.raw_keys) {
            return;
        }
        // A press is `[:key k]`, its release `[:key/up k]` (CADR-0077), so a held key can move a
        // game piece until it is let go.
        let e = match input {
            Input::Key(k) | Input::KeyDown(k) => event("key", Some(Value::keyword(&key_name(k)))),
            Input::KeyUp(k) => event("key/up", Some(Value::keyword(&key_name(k)))),
            _ => return,
        };
        self.send(e, svc);
    }
    /// Delivers what is due. However many events that is, `:view` runs once, at the end.
    fn tick(&mut self, svc: &mut dyn Services) {
        self.view_waits = true;
        self.tick_events(svc);
        self.view_waits = false;
        if self.view_due && self.error.is_none() {
            self.draw_view();
            if self.error.is_some() {
                self.saves.retry(self.src.id.as_str(), svc);
                self.saves.end();
            }
        }
    }
    fn set_link(&mut self, link: Option<crate::link::Link>) {
        if let Some(old) = self.link.take() {
            old.close();
        }
        self.link = link;
        if self.launched {
            self.open_link();
        }
    }
    fn on_suspend(&mut self, svc: &mut dyn Services) {
        self.front = false;
        self.end_demo(svc);
        self.send(event("app/suspend", None), svc);
        // The shell resets the pins now: results from before say nothing of them.
        self.host_events.clear();
        // The carried writes alone, if the call saved nothing.
        if !self.saves.has_refused() {
            self.saves.retry(self.src.id.as_str(), svc);
        }
    }
    fn on_resume(&mut self, svc: &mut dyn Services) {
        self.front = true;
        self.shift = false;
        if !self.launched {
            self.launched = true;
            if self.error.is_none() {
                self.launch(svc);
            }
            return;
        }
        self.send(event("app/resume", None), svc);
    }
    fn view(&self) -> AppView<'_> {
        if let Some(e) = &self.error {
            return AppView::Draw(e);
        }
        if let Some(c) = &self.calc {
            return AppView::Calculator(c.view());
        }
        AppView::Draw(self.st.as_ref().map_or(&[][..], |s| {
            if s.help.open { &s.help.screen } else { &s.view }
        }))
    }
    /// `[:power/sleeping]`, then the carried writes alone (`docs/design/clojure-apps.md` §3.9).
    fn on_sleep(&mut self, svc: &mut dyn Services) {
        // A resident app behind another one had its `[:app/suspend]`.
        if self.front {
            self.send(event("power/sleeping", None), svc);
        }
        self.host_events.clear();
        if !self.saves.has_refused() {
            self.retry_saves(svc);
        }
    }
    fn on_wake(&mut self, svc: &mut dyn Services) {
        self.shift = false;
        if self.front {
            self.send(event("app/resume", None), svc);
        }
    }
    fn shift_latched(&self) -> bool {
        self.calc.as_ref().is_some_and(|c| c.view().shift)
    }
    fn set_eval_vars(&mut self, ans: Option<&str>, memory_nonzero: Option<bool>) {
        ClojureApp::set_eval_vars(self, ans, memory_nonzero);
    }
    fn take_refused(&mut self) -> Option<(Vec<String>, crate::services::SaveError)> {
        ClojureApp::take_refused(self)
    }
    fn retry_saves(&mut self, svc: &mut dyn Services) {
        ClojureApp::retry_saves(self, svc);
    }
    fn failed(&self) -> bool {
        ClojureApp::failed(self)
    }
    fn declared_keys(&self) -> Option<Rc<DeclaredKeys>> {
        self.keys.clone()
    }
    fn showing_help(&self) -> bool {
        self.help_open()
    }
    fn take_eval(&mut self) -> Option<EvalRequest> {
        self.asks.pop_front()
    }
    fn on_eval(&mut self, id: i64, answer: EvalAnswer, svc: &mut dyn Services) {
        let (e, vars) = eval_service::answer_event(id, answer);
        if let Some(v) = vars {
            self.vars = v;
        }
        self.send(e, svc);
    }
    fn take_sound(&mut self) -> Option<AppSound> {
        self.sound.song.take().or_else(|| self.sound.sfx.take())
    }
    /// Not at the root while the instructions show or SHIFT waits for its C (CADR-0091): the
    /// shell then hands C to the app, which closes the screen or opens it.
    fn at_root(&self) -> bool {
        !(self.shift || self.help_open())
    }
    /// Turn the app's demo on or off (CADR-0105). On: the instructions close and the app's own
    /// player (`:demo`) plays until a person's input or an `off`. Returns true if it is on now;
    /// an app without a player, or one that failed, stays as it is.
    fn set_demo(&mut self, on: bool, svc: &mut dyn Services) -> bool {
        if !on {
            self.end_demo(svc);
            return false;
        }
        let now = svc.now_ms();
        let Some(st) = self.st.as_mut().filter(|s| s.player.is_some()) else {
            return false;
        };
        st.help.open = false;
        if st.demo.is_none() {
            st.demo = Some(Demo {
                at: now,
                held: None,
                seen: Vec::new(),
                over_at: None,
                state: None,
                seed: now as u32 | 1,
            });
        }
        true
    }

    /// True while the app's demo plays.
    fn demo_on(&self) -> bool {
        self.st.as_ref().is_some_and(|s| s.demo.is_some())
    }

    fn next_wake_ms(&self, _now: u64) -> Option<u64> {
        let st = self.st.as_ref().filter(|s| !s.help.open)?;
        [st.next_frame_at, st.timer_at, st.demo.as_ref().map(|d| d.at)]
            .into_iter()
            .flatten()
            .min()
    }
}

// ---- loading ------------------------------------------------------------------------------------

#[cfg(test)]
mod keepalive_tests {
    use super::*;

    static FED: portable_atomic::AtomicU32 = portable_atomic::AtomicU32::new(0);

    fn feed() {
        FED.fetch_add(1, portable_atomic::Ordering::Relaxed);
    }

    #[test]
    fn the_load_feeds_the_hosts_keepalive() {
        set_keepalive(Some(feed));
        let src = AppSource {
            id: AppId::from_static("user/k"),
            name: alloc::borrow::Cow::Borrowed("K"),
            files: alloc::vec![alloc::borrow::Cow::Borrowed(
                "(ns k) (def n (reduce + (range 5000)))
                 (defapp app {:id :user/k :name \"K\"} :init (fn [cx] [n []]) :update (fn [m e cx] [m []]) :view (fn [m s] []))"
            )]
            .into(),
            app_var: alloc::borrow::Cow::Borrowed("k/app"),
            screen: (128, 64),
            check_manifest: true,
        };
        let before = FED.load(portable_atomic::Ordering::Relaxed);
        assert!(load(&src, 0).is_ok());
        set_keepalive(None);
        // 5000 reduce steps are about 20 polls; other tests can only add to it.
        assert!(FED.load(portable_atomic::Ordering::Relaxed) >= before + 10);
    }
}

/// The handlers a `defapp` named: (key without colon, the declaring namespace, the expression).
type Named = Vec<(String, Gc<Namespace>, Form)>;

/// Every cancel poll of every app since start (one poll = 256 eval steps), for measurement:
/// the benchmark (`calc-bench`) reads the difference over a run of frames. It wraps.
static EVAL_POLLS: portable_atomic::AtomicU32 = portable_atomic::AtomicU32::new(0);

/// The count of cancel polls so far (one poll is 256 eval steps), across every app.
pub fn eval_polls() -> u32 {
    EVAL_POLLS.load(portable_atomic::Ordering::Relaxed)
}

/// Cancel polls of the handler call in progress (one poll = 256 eval steps).
type Budget = Gc<Cell<u32>>;

/// A fresh environment with the prelude and the app's files; the app map; the `defapp` handlers;
/// the step budget's counter.
fn load(src: &AppSource, now: u64) -> Result<(Env, Value, Named, Budget, Shake), String> {
    // One heap ceiling and one step budget for the whole load (prelude and files), so source
    // that loops at the top level is stopped too.
    crate::mem::rearm();
    let env = Env::with_prelude();
    env.compile_all();
    env.stir(now);
    // The step budget: the evaluator polls `cancel` every 256 steps; `call` resets the count.
    let polls: Budget = Gc::new(Cell::new(0));
    let p = polls.clone();
    let cancel: crate::env::CancelHook = Gc::new(move || {
        EVAL_POLLS.fetch_add(1, portable_atomic::Ordering::Relaxed);
        keepalive();
        p.set(p.get().saturating_add(1));
        p.get() > STEP_BUDGET / 256
    });
    env.set_hooks(cancel, Gc::new(|| {}));
    let mut named = Named::new();
    // The libraries cost heap for the app's whole life, so an app gets only what it can reach:
    // plisp.game (and plisp.turns, plisp.live) when it names it, and of each library only the
    // definitions its text needs.
    let names = |lib: &str| src.files.iter().any(|f| f.contains(lib));
    for (lib, left_out, feature) in [
        ("plisp.turns", cfg!(feature = "omit-link-games"), "omit-link-games"),
        ("plisp.live", cfg!(feature = "omit-link-games"), "omit-link-games"),
        ("plisp.game", cfg!(feature = "omit-game"), "omit-game"),
        ("plisp.view", cfg!(feature = "omit-view"), "omit-view"),
    ] {
        if left_out && names(lib) {
            return Err(format!(
                "{lib} is not in this image: this build leaves it out to fit the board's flash. \
                 To include it, build the firmware without the `{feature}` feature \
                 (ports/nrf52840/README.md)."
            ));
        }
    }
    let libs: Vec<&'static str> = LIBS
        .iter()
        .enumerate()
        .filter(|(i, (lib, _))| *i == 0 || names(lib))
        .map(|(_, (_, text))| *text)
        .collect();
    let mut shake = Shake::new(&libs);
    let texts: Vec<&str> = src.files.iter().map(|f| f.as_ref()).collect();
    load_libs(&env, &mut shake, &texts, &mut named)?;
    // A namespace `require`s by name (CADR-0199): baked files are its source, so a `:reload`
    // or a namespace an app requires late finds them. Installed text is not copied for it.
    if let Some(hook) = source_hook(&src.files) {
        env.set_source(Some(hook));
    }
    // The files in an order where each file's requires come first, whatever order they were
    // given in (CADR-0199): an app lists its files, not their order.
    let order = load_order(&texts)?;
    for i in order {
        let f = &src.files[i];
        eval_file(&env, f, &mut named, &mut shake.names).map_err(|e| {
            if e.starts_with("read error") {
                format!("file {}: {e}", i + 1)
            } else {
                e
            }
        })?;
    }
    // The table only matters while code is read; the shared names live on in the code. Kept,
    // its tree nodes would cost more than the sharing saves in a small game.
    shake.names = BTreeSet::new();
    let (ns, name) = src.app_var.split_once('/').ok_or("bad app var")?;
    let var = env
        .find_ns(ns)
        .and_then(|n| n.vars.borrow().get(name).cloned())
        .ok_or_else(|| format!("no {}", src.app_var))?;
    let app = var.root.borrow().clone().ok_or("app var unbound")?;
    if !matches!(app, Value::Map(_)) {
        return Err("app is not a map".to_string());
    }
    Ok((env, app, named, polls, shake))
}

/// The namespaces a file's `ns` form requires (`(:require [a.b :as x] a.c)`); none for a file with
/// no `ns` form, or one that does not read.
fn ns_requires(text: &str) -> Vec<String> {
    let Some(first) = top_level_forms(text).into_iter().next() else {
        return Vec::new();
    };
    // As `eval_file` reads it.
    let Ok(Form::List(items)) = crate::reader::read(&first.replace("^:private", "")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for clause in items.iter().skip(2) {
        let Form::List(c) = clause else { continue };
        if !matches!(c.first(), Some(Form::Keyword(k)) if &**k == "require") {
            continue;
        }
        for spec in c.iter().skip(1) {
            let name = match spec {
                Form::Symbol(n) => Some(n),
                Form::Vector(v) => match v.first() {
                    Some(Form::Symbol(n)) => Some(n),
                    _ => None,
                },
                _ => None,
            };
            if let Some(n) = name {
                out.push(n.to_string());
            }
        }
    }
    out
}

/// An order of `texts` where every file comes after the files it requires; the given order where
/// nothing says otherwise. A cycle is the load's error, as `require` words it.
fn load_order(texts: &[&str]) -> Result<Vec<usize>, String> {
    let names: Vec<Option<&str>> = texts.iter().map(|t| ns_of(t)).collect();
    // 0 not seen, 1 on the path, 2 done.
    let mut state = vec![0u8; texts.len()];
    let mut order = Vec::with_capacity(texts.len());
    let mut path: Vec<usize> = Vec::new();
    fn visit(
        i: usize,
        texts: &[&str],
        names: &[Option<&str>],
        state: &mut [u8],
        path: &mut Vec<usize>,
        order: &mut Vec<usize>,
    ) -> Result<(), String> {
        match state[i] {
            2 => return Ok(()),
            1 => {
                let at = path.iter().position(|p| *p == i).unwrap_or(0);
                // As `require` words it: `[ a ]->b->[ a ]`.
                let name = |p: usize| names[p].unwrap_or("?");
                let mid: Vec<&str> = path[at + 1..].iter().map(|p| name(*p)).collect();
                let mut chain = format!("[ {} ]", name(i));
                for m in mid {
                    chain = format!("{chain}->{m}");
                }
                return Err(format!("Cyclic load dependency: {chain}->[ {} ]", name(i)));
            }
            _ => {}
        }
        state[i] = 1;
        path.push(i);
        for r in ns_requires(texts[i]) {
            // A file may require its own namespace, as in Clojure.
            if let Some(j) = names.iter().position(|n| *n == Some(r.as_str())).filter(|j| *j != i) {
                visit(j, texts, names, state, path, order)?;
            }
        }
        path.pop();
        state[i] = 2;
        order.push(i);
        Ok(())
    }
    for i in 0..texts.len() {
        visit(i, texts, &names, &mut state, &mut path, &mut order)?;
    }
    Ok(order)
}

/// The source hook over an app's baked files (CADR-0199): a package path's text. `None` when a file
/// is installed text, which a hook would have to copy.
fn source_hook(files: &[Cow<'static, str>]) -> Option<crate::env::SourceHook> {
    let mut table: Vec<(String, &'static str)> = Vec::new();
    for f in files {
        let Cow::Borrowed(text) = f else { return None };
        if let Some(ns) = ns_of(text) {
            table.push((crate::ns::ns_path(ns), text));
        }
    }
    Some(Gc::new(move |path: &str| {
        let stem = path.strip_suffix(".clj").or_else(|| path.strip_suffix(".cljc"))?;
        // As `eval_file` reads it: `^:private` is not read yet.
        table.iter().find(|(p, _)| p == stem).map(|(_, t)| t.replace("^:private", ""))
    }))
}

/// Evaluate the host-library forms that `texts` need and that are not loaded yet.
fn load_libs(
    env: &Env,
    shake: &mut Shake,
    texts: &[&str],
    named: &mut Named,
) -> Result<(), String> {
    let images = crate::image::libs();
    for (i, list) in shake.take(texts).into_iter().enumerate() {
        // Which built-in library this is, so it finds its own image (none for another text).
        // By content: a `const` may have a different address at each use. Once per load, a few KB.
        let which = LIBS.iter().position(|(_, t)| *t == shake.texts[i]);
        let lib = which.map_or("library", |k| LIBS[k].0);
        // Each part's form from the library's code image (runtime roadmap 4.1): no read, and no
        // heap for the code. The parts are slices of the library's own split, so a part's index
        // in that split is its index in the image.
        let all = &shake.libs[i].0;
        let parts: Vec<_> = list
            .into_iter()
            .map(|part| {
                let k = all.iter().position(|q| core::ptr::eq(*q, part));
                // An image of another split (a `Shake` built from other texts) is not this one's.
                let image = which
                    .and_then(|k| images.get(k))
                    .filter(|im| im.forms.len() == all.len());
                let img = k.and_then(|k| image?.forms.get(k)?.as_ref());
                (part, img)
            })
            .collect();
        eval_parts(env, "", crate::reader::NO_LINES, parts, named, &mut shake.names).map_err(|e| format!("{lib}: {e}"))?;
    }
    Ok(())
}

/// Evaluate every top-level form of a file, in order. A `defapp` records its handler expressions
/// in `named`; every name read is shared through `names` (runtime roadmap 1.2).
fn eval_file(
    env: &Env,
    text: &str,
    named: &mut Named,
    names: &mut BTreeSet<Gc<str>>,
) -> Result<(), String> {
    // `^:private` metadata is not read yet (WS-RT); a private var is public here. (A text
    // replace: it would also touch the same characters inside a string literal.)
    let raw = text;
    let text = text.replace("^:private", "");
    // One top-level form at a time: reading the whole file as one `(do ...)` form held every
    // form of it in memory at once, and plisp.game (15 KB) then peaked near the 221 KB load
    // ceiling; one form more ran it out of memory on the site (PR #99).
    let split = top_level_forms(&text);
    // A baked app's code image (runtime roadmap 4.1), if one was built for this exact text: its
    // forms cost no heap. A count that differs means it is not this text's image.
    let img = crate::image::app(raw).filter(|i| i.forms.len() == split.len());
    let parts = split
        .into_iter()
        .enumerate()
        .map(|(k, p)| (p, img.and_then(|i| i.forms[k].as_ref())));
    let first = if edit_of_a_file(&text) { 1 } else { crate::reader::NO_LINES };
    eval_parts(env, &text, first, parts, named, names)
}

/// True if `text` is a whole file: it starts with its `ns` form. A live edit may be one form, whose
/// own lines say nothing.
fn edit_of_a_file(text: &str) -> bool {
    ns_of(text).is_some()
}

/// How many line ends of `whole` stand before its part `part`.
fn lines_before(whole: &str, part: &str) -> u32 {
    let at = (part.as_ptr() as usize).saturating_sub(whole.as_ptr() as usize);
    whole.as_bytes().get(..at).map_or(0, |b| b.iter().filter(|c| **c == b'\n').count() as u32)
}

/// Evaluate each top-level form text of `parts`, in order (`eval_file`'s loop). A part that comes
/// with an image form (`crate::image`) is not read: its form is the image's, on no heap.
fn eval_parts<'t>(
    env: &Env,
    whole: &str,
    first: u32,
    parts: impl IntoIterator<Item = (&'t str, Option<&'static Form>)>,
    named: &mut Named,
    names: &mut BTreeSet<Gc<str>>,
) -> Result<(), String> {
    let parts: Vec<(&str, Option<&'static Form>)> = parts.into_iter().collect();
    // Every form reads before any runs, as with the whole-file read: a typo in the last form
    // must not leave a live edit half applied. Each form is read and dropped here, and read
    // again below, so memory still holds one form at a time.
    for (part, _) in parts.iter().filter(|(_, img)| img.is_none()) {
        if let Err(e) = read(part) {
            let at = match first < crate::reader::NO_LINES {
                true => format!(" (the form at line {})", first + lines_before(whole, part)),
                false => String::new(),
            };
            return Err(format!("read error: {e:?}{at}"));
        }
    }
    let in_file = first < crate::reader::NO_LINES;
    let (mut line, mut from) = (first, whole);
    for (part, img) in parts {
        if in_file {
            line += lines_before(from, part);
            from = from.get(part.as_ptr() as usize - from.as_ptr() as usize..).unwrap_or("");
        }
        let mut f = match img {
            // An image form: a clone copies its top pointer only.
            Some(f) => f.clone(),
            None => match crate::reader::read_at(part, line) {
                Ok(f) => f,
                // The place is the file (`load` adds its number).
                Err(e) => return Err(format!("read error: {e:?}")),
            },
        };
        // One copy of each name in loaded code (a game's 600 symbols are about 100 names). An
        // image's names are in flash already: sharing would copy the image to the heap.
        if img.is_none() {
            crate::value::share_names(&mut f, names).map_err(|e| err_text(e))?;
        }
        let head = match &f {
            Form::List(v) => match v.first() {
                Some(Form::Symbol(s)) => s.as_str(),
                _ => "",
            },
            _ => "",
        };
        if head == "defapp"
            && let Form::List(v) = &f
        {
            named.clear();
            let ns = env.current_ns();
            for pair in v.get(3..).unwrap_or(&[]).chunks(2) {
                if let [Form::Keyword(k), expr] = pair {
                    named.push((k.clone().into(), ns.clone(), expr.clone()));
                }
            }
        }
        // The game macros expand on the host, never here (CADR-0074).
        if let Some(m) = macro_in(&f) {
            return Err(format!(
                "{m} runs on your computer. Send this code from the workbench or plisp."
            ));
        }
        // The error names where it happened, for the person who wrote the code: the namespace
        // and the form (`my.snake (def speed): ...`).
        let label = form_label(&f);
        eval(&rewrite(f), env).map_err(|e| {
            let ns = env.current_ns();
            let at = if in_file { format!(" (line {line})") } else { String::new() };
            format!("{} {label}: {}{at}", &*ns.name, err_text(e))
        })?;
    }
    Ok(())
}

/// The symbol names in `text` without their namespace (`g/handle` and `plisp.game/handle` are
/// both `handle`), outside strings and comments. Keywords and numbers are not names. Used to
/// decide which host-library definitions an app can reach (`Shake`); a name that only looks
/// like a call (inside a quoted list) still counts, so the answer errs toward loading more.
fn names_in<'t>(text: &'t str, out: &mut BTreeSet<&'t str>) {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b';' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            c if c.is_ascii_whitespace() || b"()[]{},'`~@^#".contains(&c) => i += 1,
            _ => {
                let start = i;
                while i < b.len()
                    && !b[i].is_ascii_whitespace()
                    && !b"()[]{},\";'`~@^".contains(&b[i])
                {
                    i += 1;
                }
                let tok = &text[start..i];
                if tok.starts_with(':') || tok.starts_with(|c: char| c.is_ascii_digit()) {
                    continue;
                }
                let name = match tok.rfind('/') {
                    Some(k) if k + 1 < tok.len() => &tok[k + 1..],
                    _ => tok,
                };
                out.insert(name);
            }
        }
    }
}

/// The name a top-level `def`, `defn` or `defn-` form defines, or `None` for any other form.
fn def_name(part: &str) -> Option<&str> {
    let rest = part.strip_prefix('(')?;
    let rest = rest
        .strip_prefix("defn- ")
        .or_else(|| rest.strip_prefix("defn "))
        .or_else(|| rest.strip_prefix("def "))?;
    // Metadata before the name (`^:private`, `^{:k v}` or a type hint) is skipped.
    let mut rest = rest.trim_start();
    while let Some(m) = rest.strip_prefix('^') {
        let after = if m.starts_with('{') {
            m.find('}').map_or("", |k| &m[k + 1..])
        } else {
            m.find(|c: char| c.is_ascii_whitespace())
                .map_or("", |k| &m[k..])
        };
        rest = after.trim_start();
    }
    let end = rest
        .find(|c: char| c.is_ascii_whitespace() || "()[]{}\"".contains(c))
        .unwrap_or(rest.len());
    (end > 0).then(|| &rest[..end])
}

/// Which top-level forms of the host libraries (the prelude and plisp.game) an app needs: every
/// form that is not a definition (`ns`), and each definition whose name the app's text or a
/// needed definition names, transitively. The libraries cost heap for the app's whole life (a
/// small `defn` is about 1.2 KB), so a game loads only the helpers it can reach.
struct Shake {
    /// Each library's text.
    texts: Vec<&'static str>,
    /// Each library's top-level forms, and whether each one is loaded.
    libs: Vec<(Vec<&'static str>, Vec<bool>)>,
    /// One copy of each symbol and keyword name in the code loaded so far (runtime roadmap 1.2).
    names: BTreeSet<Gc<str>>,
}

impl Shake {
    fn new(libs: &[&'static str]) -> Shake {
        Shake {
            texts: libs.to_vec(),
            libs: libs
                .iter()
                .map(|t| {
                    let parts = top_level_forms(t);
                    let n = parts.len();
                    (parts, vec![false; n])
                })
                .collect(),
            names: BTreeSet::new(),
        }
    }

    /// Mark what `texts` need and is not loaded yet, and return those forms per library, each
    /// preceded by its library's last `ns` form before it (so it is defined in its namespace).
    fn take(&mut self, texts: &[&str]) -> Vec<Vec<&'static str>> {
        let mut need: BTreeSet<&str> = BTreeSet::new();
        for t in texts {
            names_in(t, &mut need);
        }
        // Grow `need` until no loaded-to-be definition adds a name.
        let mut want: Vec<Vec<bool>> = self
            .libs
            .iter()
            .map(|(p, _)| vec![false; p.len()])
            .collect();
        loop {
            let mut grew = false;
            for (l, (parts, loaded)) in self.libs.iter().enumerate() {
                for (k, part) in parts.iter().enumerate() {
                    if loaded[k] || want[l][k] {
                        continue;
                    }
                    let take = match def_name(part) {
                        Some(n) => need.contains(n),
                        None => true,
                    };
                    if take {
                        want[l][k] = true;
                        grew = true;
                        names_in(part, &mut need);
                    }
                }
            }
            if !grew {
                break;
            }
        }
        let mut out = Vec::new();
        for (l, (parts, loaded)) in self.libs.iter_mut().enumerate() {
            let mut list = Vec::new();
            let mut ns: Option<usize> = None;
            let mut ns_sent: Option<usize> = None;
            for (k, part) in parts.iter().enumerate() {
                if def_name(part).is_none() && part.starts_with("(ns ") {
                    ns = Some(k);
                }
                if !want[l][k] {
                    continue;
                }
                loaded[k] = true;
                // A definition loaded later (a live edit) runs in its own namespace.
                if let Some(n) = ns
                    && n != k
                    && ns_sent != Some(n)
                    && !want[l][n]
                {
                    list.push(parts[n]);
                }
                if ns.is_some() {
                    ns_sent = ns;
                }
                list.push(*part);
            }
            out.push(list);
        }
        out
    }
}

/// The source text of each top-level form of `text`, in order: comments, whitespace and commas
/// between forms are skipped. Brackets are counted outside strings and comments; a form with no
/// bracket (a symbol, a number, a string) ends where its token does. Text it cannot split (an
/// unclosed bracket or string) is one last part, and `read` reports the error.
pub fn top_level_forms(text: &str) -> Vec<&str> {
    let b = text.as_bytes();
    let skip_line = |mut i: usize| {
        while i < b.len() && b[i] != b'\n' {
            i += 1;
        }
        i
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b';' {
            i = skip_line(i);
            continue;
        }
        if c.is_ascii_whitespace() || c == b',' {
            i += 1;
            continue;
        }
        let start = i;
        let mut depth = 0usize;
        let mut opened = false;
        while i < b.len() {
            match b[i] {
                b'"' => {
                    i += 1;
                    while i < b.len() && b[i] != b'"' {
                        i += if b[i] == b'\\' { 2 } else { 1 };
                    }
                    i += 1;
                    if depth == 0 {
                        // a string at the top is a whole form (or ends a prefixed one)
                        break;
                    }
                    continue;
                }
                b'\\' => {
                    // A character literal (`\(`): the character after the backslash is no bracket.
                    i += 2;
                    continue;
                }
                b';' if depth > 0 => {
                    i = skip_line(i);
                    continue;
                }
                b'(' | b'[' | b'{' => {
                    depth += 1;
                    opened = true;
                }
                b')' | b']' | b'}' => {
                    if depth == 0 && i > start {
                        // a closer right after a bare token ends that token
                        break;
                    }
                    i += 1;
                    if depth <= 1 {
                        // the form's last closer, or an unmatched one `read` reports
                        break;
                    }
                    depth -= 1;
                    continue;
                }
                c if depth == 0
                    && !opened
                    && (c.is_ascii_whitespace() || c == b',' || c == b';') =>
                {
                    break;
                }
                _ => {}
            }
            i += 1;
        }
        out.push(&text[start..i.min(b.len())]);
    }
    out
}

/// The first game macro (`crate::expand::MACROS`) called anywhere in `f`, outside a quote. An
/// `ns` form is skipped: it may refer the names (`:refer [defsprite]`) without calling them.
fn macro_in(f: &Form) -> Option<&'static str> {
    match f {
        Form::List(v) => {
            if let Some(Form::Symbol(h)) = v.first() {
                if h == "quote" || h == "ns" {
                    return None;
                }
                let bare = h.rsplit('/').next().unwrap_or(h);
                if let Some(m) = crate::expand::MACROS.iter().find(|m| **m == bare) {
                    return Some(m);
                }
            }
            v.iter().find_map(macro_in)
        }
        Form::Vector(v) | Form::Set(v) => v.iter().find_map(macro_in),
        Form::Map(v) => v
            .iter()
            .find_map(|(k, x)| macro_in(k).or_else(|| macro_in(x))),
        _ => None,
    }
}

/// `(defn tick)`, `(ns my.snake)`, or `(foo ...)` for a top-level form.
fn form_label(f: &Form) -> String {
    let Form::List(v) = f else {
        return "a top-level value".to_string();
    };
    match (v.first(), v.get(1)) {
        (Some(Form::Symbol(h)), Some(Form::Symbol(n))) => {
            format!("({} {})", h.as_str(), n.as_str())
        }
        (Some(Form::Symbol(h)), _) => format!("({} ...)", h.as_str()),
        _ => "a top-level form".to_string(),
    }
}

/// An evaluator error as the person reads it.
fn err_text(e: crate::Error) -> String {
    match e {
        crate::Error::Eval(m) if m == "cancelled" => "too slow (step budget)".to_string(),
        crate::Error::Eval(m) => m,
        other => format!("{other:?}"),
    }
}

/// Source forms the evaluator does not take yet, rewritten:
/// - `(def name "doc" value)` drops the docstring;
/// - `(defapp name manifest & handlers)` is `(def name (merge manifest (hash-map handlers...)))`
///   (`docs/design/clojure-apps.md` §3.1: a `def` of a plain map, no side effects).
fn rewrite(f: Form) -> Form {
    let Form::List(v) = f else {
        return f;
    };
    let line = v.line();
    let mut v = v.into_vec();
    let head = match v.first() {
        Some(Form::Symbol(s)) => s.clone(),
        _ => return Form::List(crate::value::Slice::from(v).at_line(line)),
    };
    if head == "def" && v.len() == 4 && matches!(v[2], Form::Str(_)) {
        v.remove(2);
    } else if (head == "defn" || head == "defn-") && v.len() >= 4 && matches!(v[2], Form::Str(_)) {
        // A docstring is never read on the device, and kept it costs heap for the app's whole
        // life (plisp.game's docstrings are a third of its source).
        v.remove(2);
    } else if head == "defapp" && v.len() >= 3 {
        let mut hm = vec![Form::Symbol("hash-map".into())];
        hm.extend(v.drain(3..));
        let manifest = v.remove(2);
        let name = v.remove(1);
        return Form::List(
            vec![
                Form::Symbol("def".into()),
                name,
                Form::List(
                    vec![
                        Form::Symbol("merge".into()),
                        manifest,
                        Form::List(hm.into()),
                    ]
                    .into(),
                ),
            ]
            .into(),
        );
    }
    Form::List(crate::value::Slice::from(v).at_line(line))
}

/// Call a handler to its end (slice 1: no preemption), within `STEP_BUDGET` steps and a fresh
/// heap ceiling (CADR-0026, as `rep` does per top-level entry). A named handler is looked up
/// again first, in its namespace, so a redefined function is the one that runs.
fn call(
    src: &AppSource,
    env: &Env,
    budget: &Budget,
    h: &Handler,
    mut args: Vec<Value>,
) -> Result<Value, String> {
    crate::mem::rearm();
    budget.set(0);
    // the one reader of the error trace: it records while this call runs, and is forgotten when it returns
    let _trace = env.trace_scope();
    env.trace().borrow_mut().clear();
    let msg = |e| {
        let text = err_text(e);
        // The failing call is over: a fresh heap ceiling and budget to read its source again.
        crate::mem::rearm();
        budget.set(0);
        let at = place(src, env);
        env.trace().borrow_mut().clear();
        match at {
            Some(at) => format!("{text}{AT}{at}"),
            None => text,
        }
    };
    let f = match h {
        Handler::Value(v) => v.clone(),
        Handler::Named(ns, form) => {
            let back = env.current_ns();
            env.set_current_ns(ns.clone());
            let r = eval(form, env);
            env.set_current_ns(back);
            r.map_err(msg)?
        }
    };
    let mut cx = Cx::new(env);
    cx.call(&f, &mut args).map_err(msg)
}

// ---- where an error happened (VM step V5) -------------------------------------------------------

/// Between an error's text and its place: in no text a person writes.
const AT: char = '\u{1}';

/// `tick line 42`, of the innermost call the error went through that is the app's own code. Nothing
/// is stored for it while the app runs well: a code word's line comes from compiling the function
/// again, and code in an image, whose forms have no lines, from its source text, read again.
fn place(src: &AppSource, env: &Env) -> Option<String> {
    let trace = env.trace().borrow();
    for (c, i, pc) in trace.calls() {
        let Some(ns) = c.home() else { continue };
        let Some(text) = src.files.iter().find(|t| ns_of(t) == Some(&*ns.name)) else { continue };
        let mut n = crate::vm::line(c, *i, *pc, env, None);
        if n == 0
            && !env.edited()
            && let Some(name) = &c.label
        {
            n = source_line(text, name, c, *i, *pc, env).unwrap_or(0);
        }
        if n != 0 {
            return Some(format!("{} line {n}", c.label.as_deref().unwrap_or("a fn")));
        }
    }
    None
}

/// The namespace a file's first form names.
fn ns_of(text: &str) -> Option<&str> {
    let first = top_level_forms(text).into_iter().next()?.strip_prefix("(ns")?;
    let name = first.trim_start();
    if name.len() == first.len() {
        return None;
    }
    name.split(|c: char| c.is_whitespace() || c == ')').next()
}

/// The line of `pc` in arity `i` of the function `name`, from its `defn` in `text`; the `defn`'s own
/// line if the two do not match.
fn source_line(
    text: &str,
    name: &str,
    c: &crate::value::Closure,
    i: usize,
    pc: u16,
    env: &Env,
) -> Option<u32> {
    crate::mem::check(2 * text.len()).ok()?;
    let text = text.replace("^:private", "");
    // The newest definition of the name is the one that runs.
    for part in top_level_forms(&text).into_iter().rev() {
        let mut words = part.split_whitespace();
        if !matches!(words.next(), Some("(defn" | "(defn-")) || words.next() != Some(name) {
            continue;
        }
        let line = 1 + lines_before(&text, part);
        let Ok(f) = crate::reader::read_at(part, line) else { return Some(line) };
        let Form::List(v) = rewrite(f) else { return Some(line) };
        let clause = match v.get(2) {
            Some(Form::Vector(ps)) => Some((&ps[..], &v[3..])),
            Some(Form::List(_)) => match v.get(2 + i) {
                Some(Form::List(cl)) => match cl.first() {
                    Some(Form::Vector(ps)) => Some((&ps[..], &cl[1..])),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        };
        let exact = clause
            .and_then(|(ps, body)| crate::forms::fnarity::clear_body_here(None, ps, body, &None).ok())
            .map_or(0, |body| crate::vm::line(c, i, pc, env, Some(&body)));
        return Some(if exact == 0 { line } else { exact });
    }
    None
}

// ---- the instructions screen (CADR-0091) ------------------------------------------------------

/// The help line at the foot of every instructions screen: how to leave it and how to come back.
pub const HELP_FOOT: &str = "= PLAY   SHIFT C HELP";

/// The instructions screen the manifest's `:help` describes: `{:lines ["..."] :theme :dark}`
/// (`:theme` is `:light` unless given). An app with no `:help` gets a screen with its name and
/// the foot only. A `:help` screen opens at launch.
fn help_of(app: &Value) -> Help {
    let help = map_get(app, "help");
    let lines = help
        .as_ref()
        .and_then(|h| map_get(h, "lines"))
        .as_ref()
        .and_then(items)
        .map(|v| {
            v.iter()
                .filter_map(|l| match l {
                    Value::Str(s) => Some(s.to_string()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let dark = help
        .as_ref()
        .and_then(|h| map_get(h, "theme"))
        .as_ref()
        .and_then(kw)
        == Some("dark");
    Help {
        lines,
        dark,
        open: help.is_some(),
        screen: Vec::new(),
    }
}

/// The instructions screen's draw list: the app's name, a rule, the lines (as many as fit, 8 px
/// apart, in the 5×7 face), and `HELP_FOOT` at the bottom; inverted for `:theme :dark`.
fn help_draw(name: &str, help: &Help, (w, h): (i32, i32)) -> Vec<DrawCmd> {
    let text = |x: i32, y: i32, t: &str, font: Font, align: Align| DrawCmd::Text {
        x,
        y,
        text: t.to_string(),
        font,
        align,
        ink: Ink::Black,
    };
    // On the panel-size screen (the least screen apps are laid out for, 160 x 120) the title, the rule, the lines
    // and the foot keep `e` dots clear of the edge; on a smaller screen they use all of it, as before.
    let e = if w >= 160 && h >= 120 { 3 } else { 0 };
    let mut out = vec![
        DrawCmd::Clear,
        text(w / 2, e, name, Font::Normal, Align::Center),
        DrawCmd::Line {
            x0: e,
            y0: 11 + e,
            x1: w - 1 - e,
            y1: 11 + e,
            ink: Ink::Black,
        },
    ];
    let foot_y = h - 8 - e;
    let room = ((foot_y - 14 - e) / 8).max(0) as usize;
    for (i, l) in help.lines.iter().take(room).enumerate() {
        out.push(text(2 + e, 14 + e + 8 * i as i32, l, Font::Small, Align::Left));
    }
    out.push(text(w / 2, foot_y, HELP_FOOT, Font::Small, Align::Center));
    if help.dark {
        out.push(DrawCmd::Invert { x: 0, y: 0, w, h });
    }
    out
}

// ---- reading values -----------------------------------------------------------------------------

fn kw(v: &Value) -> Option<&str> {
    match v {
        Value::Keyword(k) => Some(k),
        _ => None,
    }
}

fn map_get(m: &Value, key: &str) -> Option<Value> {
    match m {
        Value::Map(d) => d
            .entries()
            .iter()
            .find(|(k, _)| kw(k) == Some(key))
            .map(|(_, v)| v.clone()),
        _ => None,
    }
}

fn items(v: &Value) -> Option<&[Value]> {
    match v {
        Value::Vector(s) | Value::List(s) => Some(s.items()),
        _ => None,
    }
}

/// The model and the effects of a `[model effects]` result. The host does the sounds and the store
/// effects; it drops others.
fn model_of(v: &Value) -> Option<(Value, Value)> {
    match items(v) {
        Some([m, fx]) => Some((m.clone(), fx.clone())),
        _ => None,
    }
}

fn int(v: &Value) -> Result<i32, String> {
    match v {
        Value::Int(n) if (-(MAX_COORD as i64)..=MAX_COORD as i64).contains(n) => Ok(*n as i32),
        Value::Int(_) => Err("draw: a number is over 32767".to_string()),
        _ => Err("draw: expected an integer".to_string()),
    }
}

/// Validate and flatten the view of an app made for a smaller screen: every command moved by `at`
/// and clipped to the box (CADR-0197 decision 3; CADR-0194 decision 6).
/// The box's two clips do not count toward the app's 512 commands; the second gives back the whole
/// `screen`.
pub fn flatten_boxed(
    v: &Value,
    at: (i32, i32),
    size: (i32, i32),
    screen: (i32, i32),
) -> Result<Vec<DrawCmd>, String> {
    let cmds = items(v).ok_or("draw list must be a vector")?;
    let mut body = Vec::new();
    flatten_into(cmds, at, (at.0, at.1, size.0, size.1), 0, &mut body)?;
    let mut out = Vec::with_capacity(body.len() + 2);
    out.push(DrawCmd::Clip { x: at.0, y: at.1, w: size.0, h: size.1 });
    out.extend(body);
    out.push(DrawCmd::Clip { x: 0, y: 0, w: screen.0, h: screen.1 });
    Ok(out)
}

/// Validate and flatten a `:view` result (CADR-0066 Decision 4): groups resolved, limits checked.
pub fn flatten(v: &Value) -> Result<Vec<DrawCmd>, String> {
    let mut out = Vec::new();
    let cmds = items(v).ok_or("draw list must be a vector")?;
    let full = (i32::MIN / 4, i32::MIN / 4, i32::MAX / 2, i32::MAX / 2);
    flatten_into(cmds, (0, 0), full, 0, &mut out)?;
    Ok(out)
}

/// Sprite limits (`docs/design/game-macros.md` §3.1; CADR-0075).
pub const MAX_SPRITE_SIDE: i32 = 64;
pub const MAX_SPRITE_FRAMES: i32 = 16;

/// One frame of an inline sprite value (CADR-0075), flipped as `opts` asks: (w, h, rows of
/// (w + 7) / 8 bytes, MSB first). The value is `{:sprite/w :sprite/h :sprite/bits [..]
/// :sprite/frames n}`; frames follow each other in `:sprite/bits`. `opts` may give `:frame n`
/// (taken modulo the frame count, so a counter animates), `:flip :h` or `:v`, and `:scale 1` to `8`
/// (each pixel becomes a square of that many, CADR-0099; the drawn sides stay within 64).
fn sprite_frame(s: &Value, opts: Option<&Value>) -> Result<(i32, i32, Vec<u8>), String> {
    if !matches!(s, Value::Map(_)) {
        return Err("sprite: needs a sprite value (defsprite)".to_string());
    }
    let field = |k: &str| map_get(s, k);
    let num = |k: &str, lo: i32, hi: i32, default: Option<i32>| -> Result<i32, String> {
        match field(k) {
            None if default.is_some() => Ok(default.unwrap_or(0)),
            Some(Value::Int(v)) if (lo as i64..=hi as i64).contains(&v) => Ok(v as i32),
            _ => Err(format!("sprite: :{k} is {lo} to {hi}")),
        }
    };
    let w = num("sprite/w", 1, MAX_SPRITE_SIDE, None)?;
    let h = num("sprite/h", 1, MAX_SPRITE_SIDE, None)?;
    let frames = num("sprite/frames", 1, MAX_SPRITE_FRAMES, Some(1))?;
    let stride = ((w + 7) / 8) as usize;
    let frame_len = stride * h as usize;
    let bits = field("sprite/bits").ok_or("sprite: no :sprite/bits")?;
    let all = items(&bits).ok_or("sprite: :sprite/bits is a vector")?;
    if all.len() != frame_len * frames as usize {
        return Err("sprite: :sprite/bits has the wrong length".to_string());
    }
    let opt = |k: &str| opts.and_then(|o| map_get(o, k));
    let frame = match opt("frame") {
        None => 0,
        Some(Value::Int(f)) => f.rem_euclid(frames as i64) as usize,
        Some(_) => return Err("sprite: :frame is an integer".to_string()),
    };
    let scale = match opt("scale") {
        None => 1,
        Some(Value::Int(v)) if (1..=8).contains(&v) => v as i32,
        Some(_) => return Err("sprite: :scale is 1 to 8".to_string()),
    };
    if w * scale > MAX_SPRITE_SIDE || h * scale > MAX_SPRITE_SIDE {
        return Err("sprite: scaled over 64 pixels".to_string());
    }
    let flip = opt("flip");
    let (flip_h, flip_v) = match flip.as_ref().and_then(kw) {
        None => (false, false),
        Some("h") => (true, false),
        Some("v") => (false, true),
        Some(_) => return Err("sprite: :flip is :h or :v".to_string()),
    };
    let mut src = Vec::with_capacity(frame_len);
    for v in &all[frame * frame_len..(frame + 1) * frame_len] {
        match v {
            Value::Int(b) if (0..=255).contains(b) => src.push(*b as u8),
            _ => return Err("sprite: a byte of :sprite/bits is not 0 to 255".to_string()),
        }
    }
    if !flip_h && !flip_v && scale == 1 {
        return Ok((w, h, src));
    }
    let get = |x: i32, y: i32| src[y as usize * stride + (x / 8) as usize] & (0x80 >> (x % 8)) != 0;
    let (sw, sh) = (w * scale, h * scale);
    let out_stride = ((sw + 7) / 8) as usize;
    let mut out = vec![0u8; out_stride * sh as usize];
    for oy in 0..sh {
        for ox in 0..sw {
            let (x, y) = (ox / scale, oy / scale);
            let (sx, sy) = (
                if flip_h { w - 1 - x } else { x },
                if flip_v { h - 1 - y } else { y },
            );
            if get(sx, sy) {
                out[oy as usize * out_stride + (ox / 8) as usize] |= 0x80 >> (ox % 8);
            }
        }
    }
    Ok((sw, sh, out))
}

type R = (i32, i32, i32, i32);

fn intersect(a: R, b: R) -> R {
    let x0 = a.0.max(b.0);
    let y0 = a.1.max(b.1);
    let x1 = a.0.saturating_add(a.2).min(b.0.saturating_add(b.2));
    let y1 = a.1.saturating_add(a.3).min(b.1.saturating_add(b.3));
    (x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
}

fn flatten_into(
    cmds: &[Value],
    at: (i32, i32),
    clip: R,
    depth: usize,
    out: &mut Vec<DrawCmd>,
) -> Result<(), String> {
    for c in cmds {
        if matches!(c, Value::Nil) {
            continue;
        }
        let parts = items(c).ok_or("draw command must be a vector")?;
        let tag = parts
            .first()
            .and_then(kw)
            .ok_or("draw command needs a tag")?;
        let args = &parts[1..];
        // The options map ends a command, and starts a group (`[:group {:at …} cmd…]`).
        let opts = if tag == "group" {
            args.first()
        } else {
            args.last()
        }
        .filter(|v| matches!(v, Value::Map(_)))
        .cloned();
        let nums: Vec<&Value> = args
            .iter()
            .filter(|v| !matches!(v, Value::Map(_)))
            .collect();
        let n = |i: usize| -> Result<i32, String> {
            nums.get(i)
                .ok_or_else(|| format!("{tag}: missing argument"))
                .and_then(|v| int(v))
        };
        let ink = match opts.as_ref().and_then(|o| map_get(o, "ink")) {
            None => Ink::Black,
            Some(v) => match kw(&v) {
                Some("black") => Ink::Black,
                Some("white") => Ink::White,
                Some("xor") => Ink::Xor,
                // WS-PL-27: any other palette name is a colour (`:red`, `:green` …).
                Some(name) => match crate::palette16::index_of(name) {
                    Some(i) => Ink::Color(i),
                    None => return Err(format!("{tag}: bad :ink")),
                },
                _ => return Err(format!("{tag}: bad :ink")),
            },
        };
        let (ax, ay) = at;
        let cmd = match tag {
            "clear" => DrawCmd::Clear,
            "rect" => DrawCmd::Rect {
                x: n(0)? + ax,
                y: n(1)? + ay,
                w: n(2)?,
                h: n(3)?,
                ink,
            },
            "fill" => DrawCmd::Fill {
                x: n(0)? + ax,
                y: n(1)? + ay,
                w: n(2)?,
                h: n(3)?,
                ink,
            },
            "line" => DrawCmd::Line {
                x0: n(0)? + ax,
                y0: n(1)? + ay,
                x1: n(2)? + ax,
                y1: n(3)? + ay,
                ink,
            },
            "invert" => DrawCmd::Invert {
                x: n(0)? + ax,
                y: n(1)? + ay,
                w: n(2)?,
                h: n(3)?,
            },
            "dither" => {
                let level = n(4)?;
                if !(0..=16).contains(&level) {
                    return Err("dither: level is 0 to 16".to_string());
                }
                DrawCmd::Dither {
                    x: n(0)? + ax,
                    y: n(1)? + ay,
                    w: n(2)?,
                    h: n(3)?,
                    level: level as u8,
                }
            }
            "text" => {
                let text = match nums.get(2) {
                    Some(Value::Str(s)) => s.to_string(),
                    Some(Value::Char(c)) => c.to_string(),
                    _ => return Err("text: needs a string".to_string()),
                };
                if text.chars().count() > MAX_TEXT_CHARS {
                    return Err("text: over 64 characters".to_string());
                }
                let font = match opts
                    .as_ref()
                    .and_then(|o| map_get(o, "font"))
                    .as_ref()
                    .and_then(kw)
                {
                    Some("tiny") => Font::Tiny,
                    Some("lcd5x7") | Some("small") => Font::Small,
                    _ => Font::Normal,
                };
                let align = match opts
                    .as_ref()
                    .and_then(|o| map_get(o, "align"))
                    .as_ref()
                    .and_then(kw)
                {
                    Some("center") => Align::Center,
                    Some("right") => Align::Right,
                    _ => Align::Left,
                };
                DrawCmd::Text {
                    x: n(0)? + ax,
                    y: n(1)? + ay,
                    text,
                    font,
                    align,
                    ink,
                }
            }
            "group" => {
                if depth + 1 > MAX_GROUP_DEPTH {
                    return Err("group: nested over 4 deep".to_string());
                }
                let o = opts.clone();
                let (gx, gy) = match o.as_ref().and_then(|o| map_get(o, "at")) {
                    Some(p) => match items(&p) {
                        Some([x, y]) => (int(x)?, int(y)?),
                        _ => return Err("group: :at is [x y]".to_string()),
                    },
                    None => (0, 0),
                };
                let inner_at = (ax + gx, ay + gy);
                let inner_clip = match o.as_ref().and_then(|o| map_get(o, "clip")) {
                    Some(r) => match items(&r) {
                        Some([x, y, w, h]) => {
                            let c = (int(x)? + inner_at.0, int(y)? + inner_at.1, int(w)?, int(h)?);
                            intersect(clip, c)
                        }
                        _ => return Err("group: :clip is [x y w h]".to_string()),
                    },
                    None => clip,
                };
                if inner_clip != clip {
                    out.push(DrawCmd::Clip {
                        x: inner_clip.0,
                        y: inner_clip.1,
                        w: inner_clip.2,
                        h: inner_clip.3,
                    });
                }
                let body: Vec<Value> = args
                    .iter()
                    .filter(|v| !matches!(v, Value::Map(_)))
                    .cloned()
                    .collect();
                flatten_into(&body, inner_at, inner_clip, depth + 1, out)?;
                if inner_clip != clip {
                    out.push(DrawCmd::Clip {
                        x: clip.0,
                        y: clip.1,
                        w: clip.2,
                        h: clip.3,
                    });
                }
                // A group's clips count toward the limit too.
                if out.len() > MAX_DRAW_CMDS {
                    return Err("draw list over 512 commands".to_string());
                }
                continue;
            }
            "sprite" => {
                let s = args.first().ok_or("sprite: needs a sprite")?;
                let (w, h, bits) = sprite_frame(s, opts.as_ref())?;
                DrawCmd::Sprite {
                    x: n(0)? + ax,
                    y: n(1)? + ay,
                    w,
                    h,
                    bits,
                    ink,
                }
            }
            other => return Err(format!("unknown draw command :{other}")),
        };
        out.push(cmd);
        if out.len() > MAX_DRAW_CMDS {
            return Err("draw list over 512 commands".to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::MemoryServices;

    #[test]
    fn shake_loads_only_reachable_library_definitions() {
        let mut names = BTreeSet::new();
        names_in(
            "(ns a (:require [plisp.game :as g])) ; (comment-name)\n(g/frame \"str-name\" :kw 12 x/y)",
            &mut names,
        );
        assert_eq!(
            names.into_iter().collect::<Vec<_>>(),
            ["a", "frame", "g", "ns", "plisp.game", "y"]
        );
        assert_eq!(def_name("(defn- f [x] x)"), Some("f"));
        assert_eq!(def_name("(def two32 4294967296)"), Some("two32"));
        assert_eq!(def_name("(ns plisp.host)"), None);
        assert_eq!(def_name("(defn ^:private f [x] x)"), Some("f"));
        assert_eq!(def_name("(def ^{:doc \"d\"} g 1)"), Some("g"));
        assert_eq!(def_name("(defn ^long h [x] x)"), Some("h"));
        static LIB: &str = "(ns lib)\n(def base 1)\n(defn used [] base)\n(defn unused [] 2)\n(defn later [] (used))\n";
        let mut shake = Shake::new(&[LIB]);
        let first = shake.take(&["(lib/used)"]);
        assert_eq!(first, [["(ns lib)", "(def base 1)", "(defn used [] base)"]]);
        // A live edit that names a new helper loads it, in its namespace, and nothing again.
        let second = shake.take(&["(lib/later)"]);
        assert_eq!(second, [["(ns lib)", "(defn later [] (used))"]]);
        assert_eq!(
            shake.take(&["(lib/used) (lib/later)"]),
            [Vec::<&str>::new()]
        );
    }

    #[test]
    #[cfg(not(feature = "omit-link-games"))] // the app requires plisp.live
    fn a_live_edit_can_use_a_game_helper_the_app_did_not() {
        // Paddle loads only the plisp.game helpers it names; an edit that calls another one
        // (g/opposite, a grid helper) loads it then.
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(paddle());
        launch_past_help(&mut app, &mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        app.live_eval(
            "(ns plisp.paddle) (defn draw [m s] [[:text 0 0 (str (plisp.game/opposite :n))]])",
            &mut svc,
        )
        .expect("the edit evaluates");
        assert_eq!(texts(&app), [":s"]);
        // A single form, no ns: it lands in the app's namespace even though loading the
        // helper (g/left-of) evaluated plisp.game's ns form first.
        app.live_eval(
            "(defn draw [m s] [[:text 0 0 (str (plisp.game/left-of :n))]])",
            &mut svc,
        )
        .expect("the single form evaluates");
        assert_eq!(texts(&app), [":w"]);
    }

    #[test]
    #[cfg(not(feature = "omit-link-games"))] // the app requires plisp.live
    fn a_macro_of_one_live_edit_expands_in_the_next() {
        // CADR-0171: the host keeps the edits' macros for the app it runs.
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(paddle());
        launch_past_help(&mut app, &mut svc);
        app.live_eval(
            "(ns plisp.paddle) (defmacro shout [x] (list (quote str) x \"!\"))",
            &mut svc,
        )
        .expect("the macro is kept");
        app.live_eval("(defn draw [m s] [[:text 0 0 (shout \"hi\")]])", &mut svc)
            .expect("the next edit uses it");
        assert_eq!(texts(&app), ["hi!"]);
        // A new launch starts with none.
        let mut again = ClojureApp::installed(paddle());
        launch_past_help(&mut again, &mut svc);
        assert!(again.live_eval("(defn draw [m s] [[:text 0 0 (shout \"x\")]])", &mut svc).is_err());
    }

    #[test]
    fn defn_docstrings_are_dropped_and_string_bodies_kept() {
        let same =
            |a: &str, b: &str| assert_eq!(rewrite(read(a).unwrap()), read(b).unwrap(), "{a}");
        same("(defn f \"doc\" [x] x)", "(defn f [x] x)");
        same("(defn- f \"doc\" [x] x)", "(defn- f [x] x)");
        same("(defn f \"a string body\")", "(defn f \"a string body\")");
    }

    #[test]
    fn top_level_forms_split_a_file() {
        let src = "(ns a.b \"doc ) ;\")\n; a comment (\n(def x [1 2 {:k \"]\"}]) ; tail\n,  42 :kw \"s\" '(q) (defn f [] ;; (\n 1)\n";
        assert_eq!(
            top_level_forms(src),
            [
                "(ns a.b \"doc ) ;\")",
                "(def x [1 2 {:k \"]\"}])",
                "42",
                ":kw",
                "\"s\"",
                "'(q)",
                "(defn f [] ;; (\n 1)"
            ]
        );
        // a bracket, a quote or a semicolon in a character literal is none
        let form = r#"(def a [\( \) \" \; \\ \space \é])"#;
        let file = format!(r"{form} \( (b \[)");
        assert_eq!(top_level_forms(&file), [form, r"\(", r"(b \[)"]);
        assert_eq!(top_level_forms(r"(a) \"), ["(a)", r"\"]);
        // an unclosed form is one last part, so `read` reports it
        assert_eq!(top_level_forms("(a) (b"), ["(a)", "(b"]);
        assert_eq!(top_level_forms("a)"), ["a", ")"]);
    }

    /// A built-in-like source (manifest checked) from static text.
    fn baked(
        id: AppId,
        name: &'static str,
        files: &[&'static str],
        app_var: &'static str,
        screen: (i32, i32),
    ) -> Rc<AppSource> {
        let files: Vec<Cow<'static, str>> = files.iter().map(|f| Cow::Borrowed(*f)).collect();
        Rc::new(AppSource {
            id,
            name: Cow::Borrowed(name),
            files: files.into(),
            app_var: Cow::Borrowed(app_var),
            screen,
            check_manifest: true,
        })
    }

    fn snake() -> Rc<AppSource> {
        snake_at((128, 64))
    }

    fn snake_at(screen: (i32, i32)) -> Rc<AppSource> {
        baked(
            AppId::from_static("plisp/snake"),
            "Snake",
            &[
                include_str!("../../apps/snake/src/plisp/snake/art.clj"),
                include_str!("../../apps/snake/src/plisp/snake/input.clj"),
                include_str!("../../apps/snake/src/plisp/snake/rules.clj"),
                include_str!("../../apps/snake/src/plisp/snake/view.clj"),
                include_str!("../../apps/snake/src/plisp/snake/app.clj"),
            ],
            "plisp.snake.app/snake",
            screen,
        )
    }

    /// Paddle, its `defsprite` expanded as the package build does (CADR-0074).
    fn paddle() -> Rc<AppSource> {
        let raw = include_str!("../../apps/paddle/src/plisp/paddle.clj");
        Rc::new(AppSource {
            id: AppId::from_static("plisp/paddle"),
            name: Cow::Borrowed("Paddle"),
            files: vec![Cow::Owned(
                crate::expand::expand_source(raw).expect("expands"),
            )]
            .into(),
            app_var: Cow::Borrowed("plisp.paddle/paddle"),
            screen: (128, 64),
            check_manifest: true,
        })
    }

    /// Flap: flapping on a beat keeps the bird up while the pipes move; with no flaps it falls
    /// to the ground and the round ends.
    #[test]
    fn flap_flies_through_pipes_and_falls_without_flaps() {
        let raw = include_str!("../../apps/flap/src/plisp/flap.clj");
        let src = AppSource {
            id: AppId::from_static("plisp/flap"),
            name: Cow::Borrowed("Flap"),
            files: vec![Cow::Owned(
                crate::expand::expand_source(raw).expect("expands"),
            )]
            .into(),
            app_var: Cow::Borrowed("plisp.flap/flap-app"),
            screen: (128, 64),
            check_manifest: true,
        };
        assert_eq!(ClojureApp::check(&src), Ok(()));
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(Rc::new(src));
        launch_past_help(&mut app, &mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        assert!(
            texts(&app).contains(&"FLAP".to_string()),
            "{:?}",
            texts(&app)
        );
        // Any key starts; flapping on a beat keeps it up for a while, and the pipes move.
        app.on_key(Input::Key(Key::Digit(5)), &mut svc);
        let pipe_x = |app: &ClojureApp| {
            cmds(app).into_iter().find_map(|c| match c {
                DrawCmd::Fill { x, w: 8, .. } => Some(x),
                _ => None,
            })
        };
        let x0 = pipe_x(&app);
        for i in 0..20 {
            if i % 10 == 0 {
                app.on_key(Input::Key(Key::Digit(5)), &mut svc);
                app.on_key(Input::KeyUp(Key::Digit(5)), &mut svc);
            }
            svc.tick(50);
            app.tick(&mut svc);
            assert!(!app.failed(), "{}", app.error_text());
            // Each frame: a run that ended could restart on the next flap (a 6-frame beat did).
            assert!(!texts(&app).iter().any(|t| t == "GAME OVER"), "frame {i}");
        }
        assert!(
            !texts(&app).iter().any(|t| t == "GAME OVER" || t == "FLAP"),
            "still flying: {:?}",
            texts(&app)
        );
        assert_ne!(pipe_x(&app), x0, "the pipes moved");
        assert!(
            cmds(&app)
                .iter()
                .any(|c| matches!(c, DrawCmd::Sprite { w: 5, h: 4, .. })),
            "the bird is a sprite"
        );
        // With no flaps it falls to the ground: game over.
        for _ in 0..80 {
            svc.tick(50);
            app.tick(&mut svc);
            assert!(!app.failed(), "{}", app.error_text());
        }
        assert!(
            texts(&app).iter().any(|t| t == "GAME OVER"),
            "{:?}",
            texts(&app)
        );
    }

    /// Sound effects reach the host only when it plays sound; the newest one wins; malformed ones
    /// and other effects are dropped.
    #[test]
    fn a_sound_effect_is_read_from_the_effects() {
        let fx = |src: &str| {
            let env = Env::with_prelude();
            let form = read(src).expect("reads");
            let v = eval(&form, &env).expect("evaluates");
            let s = sounds_of(&v);
            s.song.or(s.sfx)
        };
        assert_eq!(fx("[]"), None);
        assert_eq!(fx("[[:store/put :a 1]]"), None);
        assert_eq!(
            fx("[[:sfx :eat] [:store/put :a 1]]"),
            Some(AppSound::Sfx("eat".to_string()))
        );
        assert_eq!(
            fx("[[:sfx :eat] [:sfx :die]]"),
            Some(AppSound::Sfx("die".to_string()))
        );
        assert_eq!(
            fx("[[:sfx :eat] [:sfx 3] 7 [:sfx]]"),
            Some(AppSound::Sfx("eat".to_string()))
        );
        assert_eq!(
            fx("[[:chip/song {:song/bytes [1 255]}]]"),
            Some(AppSound::Song(vec![1, 255]))
        );
        assert_eq!(fx("[[:chip/off]]"), Some(AppSound::Stop));
        assert!(matches!(
            fx("[[:chip/song \"pulse1: C4 E4\"]]"),
            Some(AppSound::Song(b)) if b.starts_with(b"SNG1")
        ));
        assert_eq!(fx("[[:chip/song \"pulse1: X4\"]]"), None);
        assert_eq!(fx("[[:chip/song {:song/bytes [1 256]}]]"), None);
        assert_eq!(fx("[[:chip/song {:song/bytes []}] [:chip/song nil]]"), None);
    }

    /// `set_sound` is one switch for the process: the tests that use it run one at a time.
    static SOUND_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Slipstream's tune: a start plays it, a pause stops it, a resume plays it again.
    #[test]
    fn slipstream_plays_its_tune_while_it_flies() {
        let files = [
            include_str!("../../apps/slipstream/src/plisp/slipstream/view3d.clj"),
            include_str!("../../apps/slipstream/src/plisp/slipstream/world.clj"),
            include_str!("../../apps/slipstream/src/plisp/slipstream/view.clj"),
            include_str!("../../apps/slipstream/src/plisp/slipstream.clj"),
        ];
        let src = baked(
            AppId::from_static("plisp/slipstream"),
            "Slipstream",
            &files,
            "plisp.slipstream/slipstream",
            (128, 64),
        );
        let _one = SOUND_TEST.lock().unwrap_or_else(|e| e.into_inner());
        set_sound(true);
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(src);
        launch_past_help(&mut app, &mut svc);
        app.on_wheel(Wheel::Click, Side::Right, &mut svc);
        let Some(AppSound::Song(tune)) = app.take_sound() else {
            panic!("no tune: {}", app.error_text());
        };
        // It loops: 2 patterns of 64 rows, 7 ticks a row = 14.9 s.
        assert_eq!(&tune[..10], b"SNG1\x01\x07\x40\x02\x02\x00");
        app.on_wheel(Wheel::Click, Side::Right, &mut svc);
        assert_eq!(app.take_sound(), Some(AppSound::Stop));
        app.on_wheel(Wheel::Click, Side::Right, &mut svc);
        assert!(matches!(app.take_sound(), Some(AppSound::Song(_))));
        set_sound(false);
    }

    /// `cx`'s `:sound`: the output and the volume 0 to 100 (`docs/design/clojure-apps.md` §3.2).
    #[test]
    fn cx_tells_the_output_and_the_volume() {
        let _one = SOUND_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let src = baked(
            AppId::from_static("plisp/t"),
            "T",
            &["(ns t)"],
            "t/app",
            (128, 64),
        );
        let mut app = ClojureApp::installed(src);
        let mut svc = MemoryServices::default();
        let mut says = |on: u32| {
            svc.pref_set(crate::view::PREF_SOUND, on);
            app.read_host(&mut svc);
            crate::printer::print(&app.sound_map())
        };
        set_sound(true);
        assert_eq!(says(1), "{:output :speaker, :volume 70}");
        assert_eq!(says(0), "{:output :muted, :volume 70}");
        set_sound(false);
        assert_eq!(says(1), "{:output :none, :volume 70}");
    }

    /// CADR-0114 decision 6: a player that presses a key its app does not declare ends the demo.
    #[test]
    fn a_demo_presses_only_declared_keys() {
        let demo = |keys: &str, wants: &str| {
            let text = format!(
                "(ns t) (defn i [cx] [{{:state :playing}} []]) (defn u [m e cx] [m []])
                 (defn v [m s] []) (defn d [m cx] {wants})
                 (def app {{:init i :update u :view v :demo d {keys}}})"
            );
            let mut app = ClojureApp::installed(Rc::new(AppSource {
                id: AppId::from_static("user/t"),
                name: Cow::Borrowed("T"),
                files: vec![Cow::Owned(text)].into(),
                app_var: Cow::Borrowed("t/app"),
                screen: (128, 64),
                check_manifest: false,
            }));
            let mut svc = MemoryServices::default();
            app.on_resume(&mut svc);
            assert_eq!(app.error_text(), "");
            assert!(app.set_demo(true, &mut svc));
            for _ in 0..10 {
                svc.tick(100);
                app.tick(&mut svc);
            }
            app.demo_on()
        };
        assert!(demo("", ":k/d8"));
        assert!(demo(":keys {:d8 \"up\"}", ":k/d8"));
        assert!(!demo(":keys {:d8 \"up\"}", ":k/d2"));
        assert!(!demo(":keys {:d8 \"up\"}", ":click"));
        assert!(demo(":keys {:click \"go\"}", ":click"));
    }

    /// Flap on a host with sound: a flap and the crash come out; a host without sound gets none.
    #[test]
    fn flap_asks_for_its_sounds() {
        let raw = include_str!("../../apps/flap/src/plisp/flap.clj");
        let src = || AppSource {
            id: AppId::from_static("plisp/flap"),
            name: Cow::Borrowed("Flap"),
            files: vec![Cow::Owned(
                crate::expand::expand_source(raw).expect("expands"),
            )]
            .into(),
            app_var: Cow::Borrowed("plisp.flap/flap-app"),
            screen: (128, 64),
            check_manifest: true,
        };
        let _one = SOUND_TEST.lock().unwrap_or_else(|e| e.into_inner());
        set_sound(true);
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(Rc::new(src()));
        launch_past_help(&mut app, &mut svc);
        app.on_key(Input::Key(Key::Digit(5)), &mut svc);
        app.take_sound();
        app.on_key(Input::Key(Key::Digit(5)), &mut svc);
        assert_eq!(app.take_sound(), Some(AppSound::Sfx("flap".to_string())));
        assert_eq!(app.take_sound(), None);
        let mut heard = Vec::new();
        for _ in 0..80 {
            svc.tick(50);
            app.tick(&mut svc);
            heard.extend(app.take_sound());
        }
        assert_eq!(heard, [AppSound::Sfx("crash".to_string())]);
        set_sound(false);
        app.on_key(Input::Key(Key::Digit(5)), &mut svc);
        app.on_key(Input::Key(Key::Digit(5)), &mut svc);
        assert_eq!(app.take_sound(), None);
    }

    /// The 60-line Snake (`docs/design/game-macros.md` §7), expanded on the host (CADR-0074):
    /// the apple is an inline sprite (CADR-0075), the snake moves, eats, grows, and dies on its
    /// body; the sounds come out as effects.
    #[test]
    fn the_sixty_line_snake_runs_after_host_expansion() {
        let raw = include_str!("../../apps/snake-mini/src/plisp/snake_mini.clj");
        // The device refuses the raw source with a message that says where to send it from.
        let raw_src = AppSource {
            id: AppId::from_static("plisp/snake-mini"),
            name: Cow::Borrowed("Mini Snake"),
            files: vec![Cow::Borrowed(raw)].into(),
            app_var: Cow::Borrowed("plisp.snake-mini/snake"),
            screen: (128, 64),
            check_manifest: true,
        };
        let e = ClojureApp::check(&raw_src).unwrap_err();
        assert!(e.contains("defsprite runs on your computer"), "{e}");
        let expanded = crate::expand::expand_source(raw).expect("expands");
        let src = AppSource {
            files: vec![Cow::Owned(expanded)].into(),
            ..raw_src
        };
        assert_eq!(ClojureApp::check(&src), Ok(()));
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(Rc::new(src));
        launch_past_help(&mut app, &mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        assert!(
            texts(&app).contains(&"SNAKE".to_string()),
            "{:?}",
            texts(&app)
        );
        let sprites = |app: &ClojureApp| {
            cmds(app)
                .into_iter()
                .filter(|c| matches!(c, DrawCmd::Sprite { w: 3, h: 3, .. }))
                .count()
        };
        assert_eq!(sprites(&app), 1, "the apple is a 3x3 sprite");
        let body = |app: &ClojureApp| {
            cmds(app)
                .into_iter()
                .filter(|c| matches!(c, DrawCmd::Fill { w: 3, h: 3, .. }))
                .count()
        };
        assert_eq!(body(&app), 3);
        let cells = |app: &ClojureApp| -> Vec<(i32, i32)> {
            cmds(app)
                .into_iter()
                .filter_map(|c| match c {
                    DrawCmd::Fill {
                        x, y, w: 3, h: 3, ..
                    } => Some((x, y)),
                    _ => None,
                })
                .collect()
        };
        // A click starts; frames move the snake. Steer up with 8, then play 30 s: it never errors.
        app.on_wheel(Wheel::Click, Side::Right, &mut svc);
        let before = cells(&app);
        app.on_key(Input::Key(Key::Digit(8)), &mut svc);
        for _ in 0..600 {
            svc.tick(50);
            app.tick(&mut svc);
            assert!(!app.failed(), "{}", app.error_text());
        }
        assert_ne!(cells(&app), before, "the snake moved");
        assert!(body(&app) >= 3);
    }

    /// Review of #117: `mod` of a BigInt stays a BigInt, so the prelude's XOR narrows with
    /// `long` before `bit-xor`. A seed or hash input past the long range still works.
    #[test]
    fn prelude_xor_and_rand_take_inputs_past_the_long_range() {
        let env = Env::with_prelude();
        let mut named = Named::new();
        eval_file(&env, PRELUDE, &mut named, &mut BTreeSet::new()).expect("the prelude loads");
        let v = |s: &str| crate::printer::print(&eval(&read(s).unwrap(), &env).unwrap());
        assert_eq!(
            v("(plisp.host/bxor32 18446744073709551615 1)"),
            "4294967294"
        );
        assert_eq!(v("(plisp.host/bxor32 12 10)"), "6");
        // 2^63 mod 2^32 is 0, so it is the zero seed.
        assert_eq!(
            v("(plisp.rand/next 9223372036854775808)"),
            v("(plisp.rand/next 0)")
        );
        assert_eq!(v("(count (plisp.hash/digest 18446744073709551615))"), "32");
    }

    /// WS-PL-27: `:ink` takes the palette's names; `:black`, `:white` and `:xor` keep their meaning.
    #[test]
    fn ink_takes_palette_colour_names() {
        let env = Env::with_prelude();
        let v = |s: &str| eval(&read(s).unwrap(), &env).unwrap();
        let out = flatten(&v(
            "[[:fill 0 0 4 4 {:ink :red}] [:text 1 2 \"OK\" {:ink :green}] [:line 0 0 3 3 {:ink :black}]]",
        ))
        .unwrap();
        assert_eq!(
            out[0],
            DrawCmd::Fill { x: 0, y: 0, w: 4, h: 4, ink: Ink::Color(13) }
        );
        assert!(matches!(out[1], DrawCmd::Text { ink: Ink::Color(9), .. }));
        assert!(matches!(out[2], DrawCmd::Line { ink: Ink::Black, .. }));
        assert!(flatten(&v("[[:fill 0 0 4 4 {:ink :mauve}]]")).is_err());
    }

    #[test]
    fn an_inline_sprite_draws_a_frame_flipped() {
        let env = Env::with_prelude();
        let v = |s: &str| eval(&read(s).unwrap(), &env).unwrap();
        // A 3x2 sprite, two frames: "X.." / "..." then ".X." / "...".
        let s = "{:sprite/w 3 :sprite/h 2 :sprite/frames 2 :sprite/bits [128 0 64 0]}";
        let out = flatten(&v(&format!("[[:sprite {s} 4 5 {{:flip :h}}]]"))).unwrap();
        assert_eq!(
            out,
            [DrawCmd::Sprite {
                x: 4,
                y: 5,
                w: 3,
                h: 2,
                bits: vec![0x20, 0],
                ink: Ink::Black
            }]
        );
        let out = flatten(&v(&format!("[[:sprite {s} 0 0 {{:frame 3}}]]"))).unwrap();
        assert!(matches!(&out[0], DrawCmd::Sprite { bits, .. } if bits == &vec![0x40, 0]));
        assert!(
            flatten(&v(
                "[[:sprite {:sprite/w 3 :sprite/h 2 :sprite/bits [1]} 0 0]]"
            ))
            .is_err()
        );
        assert!(
            flatten(&v(
                "[[:sprite {:sprite/w 99 :sprite/h 1 :sprite/bits []} 0 0]]"
            ))
            .is_err()
        );
    }

    /// CADR-0099: `:scale n` draws each pixel as an n x n square, after the frame and the flip; a
    /// sprite has at most 16 frames.
    #[test]
    fn an_inline_sprite_draws_scaled_and_has_sixteen_frames() {
        let env = Env::with_prelude();
        let run = |s: &str| flatten(&eval(&read(s).unwrap(), &env).unwrap());
        // "X.." / ".X." flipped is "..X" / ".X."; at 3 it is 9 x 6, two bytes a row.
        let s = "{:sprite/w 3 :sprite/h 2 :sprite/bits [128 64]}";
        let out = run(&format!("[[:sprite {s} 4 5 {{:flip :h :scale 3}}]]")).unwrap();
        let (top, low) = ([0b0000_0011, 0b1000_0000], [0b0001_1100, 0]);
        let bits: Vec<u8> = [top, top, top, low, low, low].concat();
        assert_eq!(
            out,
            [DrawCmd::Sprite { x: 4, y: 5, w: 9, h: 6, bits, ink: Ink::Black }]
        );
        assert_eq!(
            run(&format!("[[:sprite {s} 0 0 {{:scale 1}}]]")),
            run(&format!("[[:sprite {s} 0 0]]"))
        );
        for bad in ["0", "9", "-1", ":x"] {
            assert!(run(&format!("[[:sprite {s} 0 0 {{:scale {bad}}}]]")).is_err(), "{bad}");
        }
        let wide = "{:sprite/w 9 :sprite/h 1 :sprite/bits [255 128]}";
        assert!(run(&format!("[[:sprite {wide} 0 0 {{:scale 7}}]]")).is_ok(), "63 pixels");
        assert!(run(&format!("[[:sprite {wide} 0 0 {{:scale 8}}]]")).is_err(), "72 pixels");
        let sheet = |n: usize| {
            let bits = "128 ".repeat(n);
            format!("[[:sprite {{:sprite/w 1 :sprite/h 1 :sprite/frames {n} :sprite/bits [{bits}]}} 0 0 {{:frame 15}}]]")
        };
        assert!(run(&sheet(16)).is_ok());
        assert!(run(&sheet(17)).is_err());
    }

    /// plisp.game keeps the held keys (`:g/held`): letting go of one key while another is
    /// still down presses the newest held one again, so a game never drops its input on rolling
    /// taps. Paddle: hold a top key, press a bottom key, let go of the top one: it keeps moving
    /// down; let go of the bottom one too: it stops.
    #[test]
    #[cfg(not(feature = "omit-link-games"))] // the app requires plisp.live
    fn plisp_game_keeps_the_newest_held_key_when_another_is_let_go() {
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(paddle());
        launch_past_help(&mut app, &mut svc);
        app.on_key(Input::Key(Key::Digit(8)), &mut svc); // start
        app.on_key(Input::KeyUp(Key::Digit(8)), &mut svc);
        let pv = |app: &mut ClojureApp, svc: &mut MemoryServices| {
            app.live_eval(
                "(ns plisp.paddle) (defn draw [m s] [[:text 0 0 (str (:pv m))]])",
                svc,
            )
            .expect("the probe evaluates");
            texts(app).first().cloned().unwrap_or_default()
        };
        app.on_key(Input::Key(Key::Digit(7)), &mut svc); // top half: up
        app.on_key(Input::Key(Key::Digit(2)), &mut svc); // bottom half: down
        assert!(
            !pv(&mut app, &mut svc).starts_with('-'),
            "down while both are held"
        );
        app.on_key(Input::KeyUp(Key::Digit(7)), &mut svc);
        assert!(
            !pv(&mut app, &mut svc).starts_with('-') && pv(&mut app, &mut svc) != "0",
            "still down after the top key is let go: {}",
            pv(&mut app, &mut svc)
        );
        app.on_key(Input::KeyUp(Key::Digit(2)), &mut svc);
        assert_eq!(pv(&mut app, &mut svc), "0", "stopped when no key is held");
    }

    /// A press-counting game on plisp.game, with or without `:held`. Its screen reads
    /// "<presses><state>".
    fn taps(held: bool) -> ClojureApp {
        let raw = format!(
            "(ns t.taps (:require [plisp.app :refer [defapp]] [plisp.game :as g]))
             (defn new-game [{{:keys [best]}}] {{:n 0 :best best}})
             (defn tick [m] m)
             (defn keys-in [m in] (if (= in :release) m (update m :n inc)))
             (defn draw [m screen] [[:text 0 0 (str (:n m) (:state m))]])
             (defapp taps {{:id :t/taps :name \"Taps\" :version 1 :input #{{:raw}}}}
               :init (g/init new-game {{:cell 4 :title \"T\"}})
               :update (g/handle {{:start new-game :tick tick :keys keys-in :rate 10 :held {held}}})
               :view draw
               :subs g/subscriptions)"
        );
        let src = AppSource {
            id: AppId::from_static("t/taps"),
            name: Cow::Borrowed("Taps"),
            files: vec![Cow::Owned(
                crate::expand::expand_source(&raw).expect("expands"),
            )]
            .into(),
            app_var: Cow::Borrowed("t.taps/taps"),
            screen: (128, 64),
            check_manifest: true,
        };
        ClojureApp::installed(Rc::new(src))
    }

    /// Review of #113: a game that acts once per press gets no second press when a rolling tap
    /// lets go of one key while another is held (Flap flapped twice); only `:held` games do.
    #[test]
    fn plisp_game_presses_again_only_for_held_games() {
        for (held, want) in [(false, "2:playing"), (true, "3:playing")] {
            let mut svc = MemoryServices::default();
            let mut app = taps(held);
            launch_past_help(&mut app, &mut svc);
            app.on_key(Input::Key(Key::Digit(8)), &mut svc); // start
            app.on_key(Input::KeyUp(Key::Digit(8)), &mut svc);
            app.on_key(Input::Key(Key::Digit(4)), &mut svc); // 1
            app.on_key(Input::Key(Key::Digit(6)), &mut svc); // 2
            app.on_key(Input::KeyUp(Key::Digit(6)), &mut svc); // held: 4 again (3)
            assert_eq!(
                texts(&app).first().map(String::as_str),
                Some(want),
                "held {held}"
            );
        }
    }

    /// Review of #113: a held key that reads as :a (=) is never pressed again: it would pause.
    #[test]
    fn plisp_game_never_presses_a_held_start_key_again() {
        let mut svc = MemoryServices::default();
        let mut app = taps(true);
        launch_past_help(&mut app, &mut svc);
        app.on_key(Input::Key(Key::Eq), &mut svc); // start, and = stays down
        app.on_key(Input::Key(Key::Digit(8)), &mut svc); // 1
        app.on_key(Input::KeyUp(Key::Digit(8)), &mut svc); // = is not pressed again
        assert_eq!(texts(&app).first().map(String::as_str), Some("1:playing"));
    }

    /// Paddle, the first app on plisp.game: the ready screen, a click starts, the ball moves,
    /// top-half and bottom-half keys move the paddle, the wheel steps it, and the frame is
    /// inverted (light on dark).
    /// `omit-link-games`: an app that requires a left-out library fails to load, in plain words that
    /// say how to include it, and one that does not is unaffected.
    #[cfg(feature = "omit-link-games")]
    #[test]
    fn a_left_out_link_library_says_so_in_plain_words() {
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(paddle());
        launch_past_help(&mut app, &mut svc);
        assert!(app.failed());
        let t = app.error_text();
        assert!(t.contains("plisp.live is not in this image"), "{t}");
        assert!(t.contains("omit-link-games"), "{t}");
    }

    #[test]
    #[cfg(not(feature = "omit-link-games"))] // the app requires plisp.live
    fn paddle_runs_on_the_game_helpers() {
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(paddle());
        launch_past_help(&mut app, &mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        assert!(
            texts(&app).contains(&"PADDLE".to_string()),
            "{:?}",
            texts(&app)
        );
        assert!(matches!(cmds(&app).last(), Some(DrawCmd::Invert { .. })));
        assert_eq!(app.next_wake_ms(0), None, "ready: no frames");
        // Any key starts from ready (the input is not applied).
        app.on_key(Input::Key(Key::Digit(8)), &mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        assert!(
            texts(&app).is_empty(),
            "playing: no message {:?}",
            texts(&app)
        );
        let fills = |app: &ClojureApp| -> Vec<(i32, i32, i32, i32)> {
            cmds(app)
                .into_iter()
                .filter_map(|c| match c {
                    DrawCmd::Fill { x, y, w, h, .. } => Some((x, y, w, h)),
                    _ => None,
                })
                .collect()
        };
        // The player's paddle is the 2-wide fill at x = 2; the ball is the 2x2 fill not on the net.
        let paddle_y = |app: &ClojureApp| {
            fills(app)
                .into_iter()
                .find(|f| f.0 == 2 && f.2 == 2 && f.3 > 2)
                .map(|f| f.1)
                .expect("a paddle")
        };
        let y0 = paddle_y(&app);
        // A top-half key (7) sends the paddle up until a stop; a few frames later it moved.
        app.on_key(Input::Key(Key::Digit(7)), &mut svc);
        for _ in 0..4 {
            svc.tick(50);
            app.tick(&mut svc);
        }
        assert!(!app.failed(), "{}", app.error_text());
        let y1 = paddle_y(&app);
        assert!(y1 < y0, "up: {y0} -> {y1}");
        // The middle row (5) stops it; a bottom-half key (0) sends it down.
        app.on_key(Input::Key(Key::Digit(5)), &mut svc);
        svc.tick(50);
        app.tick(&mut svc);
        let y2 = paddle_y(&app);
        svc.tick(50);
        app.tick(&mut svc);
        assert_eq!(paddle_y(&app), y2, "stopped");
        app.on_key(Input::Key(Key::Digit(0)), &mut svc);
        for _ in 0..3 {
            svc.tick(50);
            app.tick(&mut svc);
        }
        assert!(paddle_y(&app) > y2, "down");
        // Letting go of the key stops it (CADR-0077: the release is [:key/up k]).
        app.on_key(Input::KeyUp(Key::Digit(0)), &mut svc);
        let y_let_go = paddle_y(&app);
        for _ in 0..3 {
            svc.tick(50);
            app.tick(&mut svc);
        }
        assert_eq!(paddle_y(&app), y_let_go, "let go: stopped");
        // Held, then paused, released while paused, resumed: it does not drift on its own.
        app.on_key(Input::Key(Key::Digit(2)), &mut svc);
        app.on_wheel(Wheel::Click, Side::Right, &mut svc); // pause
        app.on_key(Input::KeyUp(Key::Digit(2)), &mut svc);
        app.on_wheel(Wheel::Click, Side::Right, &mut svc); // resume
        let y_resumed = paddle_y(&app);
        for _ in 0..3 {
            svc.tick(50);
            app.tick(&mut svc);
        }
        assert_eq!(paddle_y(&app), y_resumed, "no drift after a pause");
        // A wheel turn toward the top steps it up at once.
        let y3 = paddle_y(&app);
        app.on_wheel(Wheel::Turn(1), Side::Right, &mut svc);
        assert!(paddle_y(&app) < y3, "wheel up");
        // Play on for 60 s: the match never errors, and the ball never settles on one row (the
        // the maintainer saw it stall, flat between two still paddles; a hit never leaves flat now).
        let ball_y = |app: &ClojureApp| {
            fills(app)
                .into_iter()
                .find(|f| f.2 == 2 && f.3 == 2 && f.0 != 63)
                .map(|f| f.1)
        };
        // While a match plays (no message on screen), the ball never keeps one row for 2 s; a
        // serve waits 0.75 s, so a longer run on one row is the stall.
        let (mut run, mut last, mut longest, mut playing_frames) = (0, None, 0, 0);
        for _ in 0..1200 {
            svc.tick(50);
            app.tick(&mut svc);
            assert!(!app.failed(), "{}", app.error_text());
            if !texts(&app).is_empty() {
                // Game over: start a new match, so the whole minute is play.
                app.on_wheel(Wheel::Click, Side::Right, &mut svc);
                run = 0;
                last = None;
                continue;
            }
            playing_frames += 1;
            let y = ball_y(&app);
            run = if y == last { run + 1 } else { 0 };
            longest = longest.max(run);
            last = y;
        }
        assert!(playing_frames > 600, "mostly play: {playing_frames}");
        // The stall's cause, directly: a dead-centre hit (offset 0) used to leave with vy 0.
        app.live_eval(
            "(ns plisp.paddle) (defn draw [m s] [[:text 0 0 (str (:vy (hit {:by 144 :ph 12 :vx -20} 64)) \" \" (:vy (hit {:by 144 :ph 12 :vx -20 :hits 1} 64)))]])",
            &mut svc,
        )
        .expect("the probe evaluates");
        assert_eq!(
            texts(&app),
            ["-5 5"],
            "a centre hit leaves at a slope, alternating"
        );
        assert!(
            longest < 40,
            "the ball stayed on one row for {longest} frames"
        );
        // A click pauses.
        let state_now = texts(&app);
        if state_now.is_empty() {
            app.on_wheel(Wheel::Click, Side::Right, &mut svc);
            assert!(
                texts(&app).contains(&"PAUSED".to_string()),
                "{:?}",
                texts(&app)
            );
        }
    }

    /// The first resume launches the app; C closes its instructions screen (CADR-0091), so a
    /// test starts where a player does after reading them.
    fn launch_past_help(app: &mut ClojureApp, svc: &mut MemoryServices) {
        app.on_resume(svc);
        if app.help_open() {
            app.on_key(Input::Key(Key::C), svc);
        }
    }

    fn launched() -> (ClojureApp, MemoryServices) {
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(snake());
        launch_past_help(&mut app, &mut svc);
        (app, svc)
    }

    fn cmds(app: &ClojureApp) -> Vec<DrawCmd> {
        match app.view() {
            AppView::Draw(c) => c.to_vec(),
            _ => panic!("not a draw view"),
        }
    }

    fn texts(app: &ClojureApp) -> Vec<String> {
        cmds(app)
            .into_iter()
            .filter_map(|c| match c {
                DrawCmd::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn snake_launches_and_draws_its_ready_screen() {
        let (app, _) = launched();
        assert!(!app.failed(), "{}", app.error_text());
        assert_eq!(app.id().as_str(), "plisp/snake");
        assert_eq!(app.name(), "Snake");
        let t = texts(&app);
        assert!(t.contains(&"SNAKE".to_string()), "{t:?}");
        assert!(t.contains(&"click to start".to_string()), "{t:?}");
        assert!(t.contains(&"HI 0".to_string()), "{t:?}");
        // Three body cells and the food (the snake is 3 long).
        let fills = cmds(&app)
            .iter()
            .filter(|c| matches!(c, DrawCmd::Fill { .. }))
            .count();
        assert_eq!(fills, 3);
        // Ready: no frames wanted, so the target can stop repainting.
        assert_eq!(app.next_wake_ms(0), None);
    }

    #[test]
    fn a_click_starts_the_game_and_frames_move_the_snake() {
        let (mut app, mut svc) = launched();
        app.on_wheel(Wheel::Click, Side::Right, &mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        assert!(
            !texts(&app).contains(&"SNAKE".to_string()),
            "the ready text goes"
        );
        let wake = app.next_wake_ms(svc.now).expect("playing wants frames");
        let body = |app: &ClojureApp| -> Vec<(i32, i32)> {
            cmds(app)
                .into_iter()
                .filter_map(|c| match c {
                    DrawCmd::Fill { x, y, .. } => Some((x, y)),
                    _ => None,
                })
                .collect()
        };
        let before = body(&app);
        // Run 1 s of device time at 20 fps: at 5 steps a second the head moves.
        for _ in 0..20 {
            svc.tick(50);
            app.tick(&mut svc);
        }
        assert!(wake <= 1000);
        assert!(!app.failed(), "{}", app.error_text());
        assert_ne!(body(&app), before, "the snake moved");
        // A turn steers (no error), and a click pauses: frames stop.
        app.on_wheel(Wheel::Turn(1), Side::Right, &mut svc);
        app.on_wheel(Wheel::Click, Side::Right, &mut svc);
        assert!(
            texts(&app).contains(&"PAUSED".to_string()),
            "{:?}",
            texts(&app)
        );
        assert_eq!(app.next_wake_ms(svc.now), None);
    }

    #[test]
    fn a_hung_handler_hostile_coordinates_and_a_kept_timer_are_contained() {
        // A handler that never ends is stopped by the step budget: APP ERROR, not a hang.
        let hang = baked(
            AppId::from_static("test/hang"),
            "Hang",
            &[
                "(ns test.hang) (def app {:id :test/hang :name \"Hang\" :init (fn [cx] [0 []]) :update (fn [m e cx] (loop [i 0] (recur (inc i)))) :view (fn [m s] [[:clear]]) :subs (fn [m] {:timer 100})})",
            ],
            "test.hang/app",
            (128, 64),
        );
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(hang);
        launch_past_help(&mut app, &mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        // The timer at 100 fires once, although :subs keeps returning it ...
        assert_eq!(app.next_wake_ms(0), Some(100));
        svc.tick(150);
        app.tick(&mut svc);
        // ... and its [:timer] runs the hanging update: stopped by the budget.
        assert!(app.failed());
        assert!(
            app.error_text().contains("step budget"),
            "{}",
            app.error_text()
        );
        // Coordinates past ±32767 are refused, so no sum can overflow.
        let env = Env::with_prelude();
        let v = |s: &str| eval(&read(s).unwrap(), &env).unwrap();
        assert!(flatten(&v("[[:group {:at [2147483647 0]} [:fill 1 0 1 1]]]")).is_err());
        assert!(flatten(&v("[[:rect 0 99999 1 1]]")).is_err());
        assert!(flatten(&v("(vec (repeat 300 [:group {:clip [0 0 1 1]}]))")).is_err());
    }

    /// CADR-0106 decision 6: the side is the last element of a wheel event, and the click that =
    /// makes on the instructions screen has none.
    #[test]
    fn wheel_events_end_with_the_side() {
        let src = baked(
            AppId::from_static("test/sides"),
            "Sides",
            &[
                "(ns test.sides) (def app {:id :test/sides :name \"Sides\" :help {:lines [\"X\"] :theme :light} :input #{:raw} :init (fn [cx] [[] []]) :update (fn [m e cx] [(conj m e) []]) :view (fn [m s] (vec (map-indexed (fn [i e] [:text 0 (* 8 i) (pr-str e)]) m)))})",
            ],
            "test.sides/app",
            (128, 64),
        );
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(src);
        app.on_resume(&mut svc);
        app.on_key(Input::Key(Key::Eq), &mut svc);
        app.on_wheel(Wheel::Turn(-2), Side::Left, &mut svc);
        app.on_wheel(Wheel::Click, Side::Right, &mut svc);
        app.on_wheel(Wheel::DoubleClick, Side::Left, &mut svc);
        assert_eq!(
            texts(&app),
            ["[:wheel/click]", "[:wheel/turn -2 :left]", "[:wheel/click :right]", "[:wheel/double-click :left]"]
        );
    }

    /// CADR-0106 decision 7: each helper follows both wheels, or the one it is given; an event with
    /// no side counts for all.
    #[test]
    fn plisp_game_takes_a_wheel_choice() {
        let src = baked(
            AppId::from_static("test/choice"),
            "Choice",
            &[
                "(ns test.choice (:require [plisp.game :as g])) (def evs [[:wheel/turn 2 :left] [:wheel/turn -1 :right] [:wheel/turn 1] [:wheel/click :left] [:wheel/click] [:key :k/d8]]) (defn row [f] (apply str (interpose \" \" (map f evs)))) (def app {:id :test/choice :name \"Choice\" :init (fn [cx] [{} []]) :update (fn [m e cx] [m []]) :view (fn [m s] [[:text 0 0 (row g/wheel)] [:text 0 8 (row (fn [e] (g/wheel e :left)))] [:text 0 16 (row (fn [e] (g/wheel e :right)))] [:text 0 24 (row (fn [e] (g/wheel e :both)))] [:text 0 32 (row g/click?)] [:text 0 40 (row (fn [e] (g/click? e :right)))] [:text 0 48 (row (fn [e] (count (g/buttons e))))] [:text 0 56 (row (fn [e] (count (g/buttons e :right))))] [:text 0 64 (row (fn [e] (count (g/halves e :left))))]])})",
            ],
            "test.choice/app",
            (128, 128),
        );
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(src);
        app.on_resume(&mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        assert_eq!(
            texts(&app),
            [
                "2 -1 1 0 0 0",
                "2 0 1 0 0 0",
                "0 -1 1 0 0 0",
                "2 -1 1 0 0 0",
                "false false false true true false",
                "false false false false true false",
                "2 1 1 1 1 1",
                "0 1 1 0 1 1",
                "2 0 1 1 1 1",
            ]
        );
    }

    /// CADR-0091: an app with `:help` opens on its instructions screen; = closes it and reaches
    /// the app; SHIFT then C opens it again (the app first gets `[:app/resume]`, so a game
    /// pauses); C closes it without reaching the app; `:theme :dark` inverts it; while it shows
    /// the app gets no key, frame or timer, and the app is not at its root.
    #[test]
    fn the_instructions_screen_opens_at_launch_and_on_shift_c() {
        let src = baked(
            AppId::from_static("test/help"),
            "Help",
            &[
                "(ns test.help) (def app {:id :test/help :name \"Help\" :help {:lines [\"8 2  UP DOWN\"] :theme :dark} :input #{:raw} :init (fn [cx] [[] []]) :update (fn [m e cx] [(conj m (str (first e) (second e))) []]) :view (fn [m s] [[:text 0 0 (apply str m)]]) :subs (fn [m] {:frames 20})})",
            ],
            "test.help/app",
            (128, 64),
        );
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(src);
        app.on_resume(&mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        assert!(app.help_open(), "it opens at launch");
        assert!(!app.at_root(), "C closes the screen, it does not leave");
        let t = texts(&app);
        assert!(
            t.contains(&"Help".to_string()) && t.contains(&"8 2  UP DOWN".to_string()),
            "{t:?}"
        );
        assert!(t.contains(&HELP_FOOT.to_string()), "{t:?}");
        assert!(
            matches!(cmds(&app).last(), Some(DrawCmd::Invert { .. })),
            ":theme :dark"
        );
        assert_eq!(app.next_wake_ms(0), None, "no frames while it shows");
        app.on_key(Input::KeyDown(Key::Digit(8)), &mut svc);
        app.on_key(Input::KeyUp(Key::Digit(8)), &mut svc);
        assert!(app.help_open(), "other keys wait");
        app.on_key(Input::KeyDown(Key::Eq), &mut svc);
        assert!(!app.help_open() && app.at_root());
        assert_eq!(texts(&app), [":wheel/click"], "= reaches the app as a click");
        // SHIFT then C: the app gets the SHIFT and [:app/resume], then the screen shows.
        app.on_key(Input::KeyDown(Key::Shift), &mut svc);
        assert!(!app.at_root(), "SHIFT waits for its C");
        app.on_key(Input::KeyUp(Key::Shift), &mut svc);
        app.on_key(Input::Key(Key::C), &mut svc);
        assert!(app.help_open());
        app.on_key(Input::Key(Key::C), &mut svc);
        assert!(!app.help_open());
        assert_eq!(
            texts(&app),
            [":wheel/click:key:k/shift:key/up:k/shift:app/resume"],
            "C closes it and does not reach the app"
        );
        // SHIFT then another key: no screen, and C leaves again.
        app.on_key(Input::KeyDown(Key::Shift), &mut svc);
        app.on_key(Input::KeyDown(Key::Digit(4)), &mut svc);
        assert!(app.at_root());
    }

    #[test]
    fn a_kept_timer_fires_once() {
        let tick = baked(
            AppId::from_static("test/tick"),
            "Tick",
            &[
                "(ns test.tick) (def app {:id :test/tick :name \"Tick\" :init (fn [cx] [0 []]) :update (fn [m e cx] [(if (= (first e) :timer) (inc m) m) []]) :view (fn [m s] [[:text 0 0 (str m)]]) :subs (fn [m] {:timer 100})})",
            ],
            "test.tick/app",
            (128, 64),
        );
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(tick);
        launch_past_help(&mut app, &mut svc);
        for _ in 0..5 {
            svc.tick(100);
            app.tick(&mut svc);
        }
        assert_eq!(texts(&app), ["1"], "{}", app.error_text());
        assert_eq!(app.next_wake_ms(svc.now), None);
    }

    #[test]
    fn a_live_edit_reaches_the_running_app() {
        let (mut app, mut svc) = launched();
        app.on_wheel(Wheel::Click, Side::Right, &mut svc);
        // Redefine the view function the `defapp` names (`view/draw`): the next view uses it.
        app.live_eval(
            "(ns plisp.snake.view) (defn draw [m s] [[:clear] [:text 0 0 \"LIVE\"]])",
            &mut svc,
        )
        .expect("the edit evaluates");
        assert_eq!(texts(&app), ["LIVE"]);
        // And the model is kept: frames still move the game (the update handler is unchanged).
        svc.tick(250);
        app.tick(&mut svc);
        assert!(!app.failed(), "{}", app.error_text());
    }

    /// An app that draws one pixel at the screen's bottom-right corner, as its `(:screen cx)` gives it.
    fn corner_app(file: &'static str) -> Rc<AppSource> {
        baked(AppId::from_static("test/corner"), "Corner", &[file], "test.corner/app", (200, 120))
    }

    #[test]
    fn snake_stretches_to_the_whole_screen_at_200x120_and_160x120() {
        // SCR1-T1, the tracer: Snake says `:screen :stretch` and lays out with plisp.view, so it is
        // not boxed; its HI score sits at the right edge of each screen.
        for (w, h) in [(200, 120), (160, 120)] {
            let mut svc = MemoryServices::default();
            let mut app = ClojureApp::installed(snake_at((w, h)));
            launch_past_help(&mut app, &mut svc);
            assert!(!app.failed(), "{}", app.error_text());
            let c = cmds(&app);
            assert!(!c.iter().any(|d| matches!(d, DrawCmd::Clip { .. })), "not boxed at {w}x{h}: {c:?}");
            assert!(
                c.iter().any(|d| matches!(d, DrawCmd::Text { x, text, .. } if *x == w - 1 && text.starts_with("HI"))),
                "HI at the right edge of {w}x{h}: {c:?}"
            );
        }
    }

    #[test]
    fn an_app_made_for_128x64_is_boxed_in_the_middle_of_a_bigger_screen() {
        // CADR-0197 decision 3 / CADR-0194 decision 6: no `:screen :stretch`, so the app sees 128 x 64,
        // and its drawing is moved to (36, 28) on 200 x 120 and clipped to the box.
        let src = corner_app("(ns test.corner) (def app {:id :test/corner :name \"Corner\" :init (fn [cx] [(:screen cx) []]) :update (fn [m e cx] [m []]) :view (fn [m s] [[:fill (dec (:w s)) (dec (:h s)) 1 1] [:fill 500 0 1 1]])})");
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(src);
        launch_past_help(&mut app, &mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        let c = cmds(&app);
        assert_eq!(c.first(), Some(&DrawCmd::Clip { x: 36, y: 28, w: 128, h: 64 }));
        assert!(c.contains(&DrawCmd::Fill { x: 36 + 127, y: 28 + 63, w: 1, h: 1, ink: Ink::Black }), "{c:?}");
        assert_eq!(c.last(), Some(&DrawCmd::Clip { x: 0, y: 0, w: 200, h: 120 }), "the box's clip is lifted after it");
    }

    #[test]
    fn a_stretch_app_gets_the_whole_screen_and_lays_out_with_plisp_view() {
        let src = corner_app("(ns test.corner (:require [plisp.view :as v])) (def app {:id :test/corner :name \"Corner\" :screen :stretch :init (fn [cx] [0 []]) :update (fn [m e cx] [m []]) :view (fn [m s] (let [[x y] (v/at s [:right :bottom] [10 4] [1 2]) [sx sy sw sh] (v/safe s)] [[:fill x y 10 4] [:fill sx sy sw 1] [:fill (v/x s :center 20) (v/part (:h s) 1 3) 20 1] (v/in-safe s [:fill 0 0 1 1])]))})");
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(src);
        launch_past_help(&mut app, &mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        let c = cmds(&app);
        let fill = |x, y, w, h| DrawCmd::Fill { x, y, w, h, ink: Ink::Black };
        assert_eq!(c[0], fill(200 - 10 - 1, 120 - 4 - 2, 10, 4));
        assert_eq!(c[1], fill(20, 0, 160, 1), "the 160 x 120 safe area in the middle");
        assert_eq!(c[2], fill(90, 40, 20, 1));
        assert!(c.contains(&fill(20, 0, 1, 1)), "{c:?}");
    }

    #[test]
    fn the_cadr_0209_helpers_run_on_the_device_evaluator() {
        // docs/design/screen-size.md section 3: every helper, as plisp-ref's view_test checks it on bb.
        let src = corner_app("(ns test.corner (:require [plisp.view :as v])) (def app {:id :test/corner :name \"Corner\" :screen :stretch :init (fn [cx] [0 []]) :update (fn [m e cx] [m []]) :view (fn [m s] (let [[[_ rw] [px pw]] (v/split (:w s) :fill 56) cs (v/cells (:w s) 3 2) {:keys [top rows start]} (v/list-window 3 1 9 (:h s) 11) st (v/stack-up [1 2 3] 60 (:h s) 11) k (v/fit-scale [16 16] [rw (quot (:h s) 3)] 1 2) art (v/for-size s {[128 64] 1 [200 120] 2})] [[:fill 0 0 rw pw] [:fill (first (nth cs 2)) (second (nth cs 2)) 1 1] [:fill top rows (inc start) 1] [:fill (first (first st)) (count (v/rows 10 54 11)) 1 1] [:fill k art (v/text-w \"abc\" :tiny) (v/between 12 103 27)] [:fill (v/from-64 s 26) (v/cover (:w s) 52 20) (v/frac (:w s) 100) (v/unfrac (:w s) 500)] [:fill 0 0 (v/text-w \"ab\" nil) (count (v/rows 10 54 11 2))] [:fill (second (nth (v/split 137 32 :fill :fill 32) 1)) (:start (v/list-window 10 5 9 64 11)) (if (nil? (v/for-size {:w 100 :h 50} {[128 64] 1})) 1 0) (- (v/frac 200 -5))]]))})");
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(src);
        launch_past_help(&mut app, &mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        let c = cmds(&app);
        let fill = |x, y, w, h| DrawCmd::Fill { x, y, w, h, ink: Ink::Black };
        assert_eq!(c[0], fill(0, 0, 144, 56), "a sidebar: the room is 144, the panel 56");
        assert_eq!(c[1], fill(134, 64, 1, 1), "the third of three cells across 200");
        assert_eq!(c[2], fill(37, 5, 0, 1), "three items and their bumpers, centred");
        assert_eq!(c[3], fill(87, 4, 1, 1), "the oldest of three stacked on 120 rows; four rows from 10 to 54");
        assert_eq!(c[4], fill(2, 2, 11, 44), "fit-scale, for-size, text-w and between");
        assert_eq!(c[5], fill(48, 5, 500, 100), "from-64, cover, frac and unfrac");
        assert_eq!(c[6], fill(0, 0, 12, 2), "the default font; rows with a limit");
        assert_eq!(c[7], fill(37, 3, 1, 25), "the odd pixel to the first fill, a scrolled window, no size fits, a negative fraction");
    }

    #[test]
    fn a_128x32_screen_is_still_the_apps_own() {
        let file = "(ns test.corner) (def app {:id :test/corner :name \"Corner\" :init (fn [cx] [0 []]) :update (fn [m e cx] [m []]) :view (fn [m s] [[:fill (dec (:w s)) (dec (:h s)) 1 1]])})";
        let src = baked(AppId::from_static("test/corner"), "Corner", &[file], "test.corner/app", (128, 32));
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(src);
        launch_past_help(&mut app, &mut svc);
        assert_eq!(cmds(&app), vec![DrawCmd::Fill { x: 127, y: 31, w: 1, h: 1, ink: Ink::Black }]);
    }

    #[test]
    fn a_boxed_app_keeps_all_512_commands() {
        let file = "(ns test.corner) (def app {:id :test/corner :name \"Corner\" :init (fn [cx] [0 []]) :update (fn [m e cx] [m []]) :view (fn [m s] (vec (repeat 512 [:fill 0 0 1 1])))})";
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(corner_app(file));
        launch_past_help(&mut app, &mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        assert_eq!(cmds(&app).len(), 514);
    }

    #[test]
    fn parts_in_the_manifest_are_read_and_a_bad_one_is_refused() {
        let app = |parts: &str| {
            let src = corner_app(alloc::boxed::Box::leak(format!("(ns test.corner) (def app {{:id :test/corner :name \"Corner\" {parts} :uses #{{:io}} :init (fn [cx] [0 []]) :update (fn [m e cx] [m []]) :view (fn [m s] [])}})").into_boxed_str()));
            let mut svc = MemoryServices::default();
            let mut app = ClojureApp::installed(src);
            launch_past_help(&mut app, &mut svc);
            app
        };
        let a = app(":parts #{:sht40 :lis3dh}");
        assert!(!a.failed(), "{}", a.error_text());
        assert_eq!(a.parts(), ["lis3dh", "sht40"]);
        assert!(app("").parts().is_empty());
        for bad in [":parts [:lis3dh]", ":parts #{\"lis3dh\"}", ":parts :lis3dh"] {
            assert!(app(bad).failed(), "{bad}");
        }
    }

    #[test]
    fn a_screen_key_other_than_stretch_is_refused() {
        let src = corner_app("(ns test.corner) (def app {:id :test/corner :name \"Corner\" :screen [200 120] :init (fn [cx] [0 []]) :update (fn [m e cx] [m []]) :view (fn [m s] [])})");
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(src);
        launch_past_help(&mut app, &mut svc);
        assert!(app.failed());
    }

    #[test]
    fn raw_keys_reach_the_app_with_k_names() {
        assert_eq!(key_name(Key::Digit(8)), "k/d8");
        assert_eq!(key_name(Key::MPlus), "k/mplus");
        let (mut app, mut svc) = launched();
        app.on_wheel(Wheel::Click, Side::Right, &mut svc);
        app.on_key(Input::Key(Key::Digit(8)), &mut svc);
        assert!(!app.failed(), "{}", app.error_text());
    }

    #[test]
    fn a_broken_app_shows_app_error_and_stops() {
        let bad = baked(
            AppId::from_static("test/bad"),
            "Bad",
            &[
                "(ns test.bad) (def app {:id :test/bad :name \"Bad\" :init (fn [cx] (/ 1 0)) :update (fn [m e cx] [m []]) :view (fn [m s] [])})",
            ],
            "test.bad/app",
            (128, 64),
        );
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(bad);
        launch_past_help(&mut app, &mut svc);
        assert!(app.failed());
        assert_eq!(texts(&app)[0], "APP ERROR");
        // A manifest that names another app is refused.
        let other = baked(
            AppId::from_static("test/other"),
            "Other",
            &[
                "(ns test.o) (def app {:id :test/bad :name \"Other\" :init (fn [cx] [0 []]) :update (fn [m e cx] [m []]) :view (fn [m s] [])})",
            ],
            "test.o/app",
            (128, 64),
        );
        let mut app = ClojureApp::installed(other);
        launch_past_help(&mut app, &mut svc);
        assert!(app.failed());
    }

    #[test]
    fn the_battery_is_data_an_app_may_draw() {
        // CADR-0078: the app owns the screen; the battery comes in the screen map, and
        // g/battery draws it where the app chooses (nothing when the target has no battery).
        let src = baked(
            AppId::from_static("test/bat"),
            "Bat",
            &[
                "(ns test.bat (:require [plisp.game :as g])) (def app {:id :test/bat :name \"Bat\" :init (fn [cx] [0 []]) :update (fn [m e cx] [m []]) :view (fn [m s] (into [[:clear] [:text 0 10 (str (get-in s [:battery :level] \"none\"))]] (g/battery s 0 0)))})",
            ],
            "test.bat/app",
            (128, 64),
        );
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(src.clone());
        launch_past_help(&mut app, &mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        assert_eq!(texts(&app), ["none"]);
        assert!(!cmds(&app).iter().any(|c| matches!(c, DrawCmd::Rect { .. })));
        svc.power = Some(crate::services::PowerState {
            level_pct: 50,
            plugged: false,
            charging: false,
        });
        let mut app = ClojureApp::installed(src);
        launch_past_help(&mut app, &mut svc);
        assert_eq!(texts(&app), ["50"], "{}", app.error_text());
        // The glyph: an outline, the tip, and a fill of 3 of 6 pixels at 50 %.
        assert!(cmds(&app).contains(&DrawCmd::Fill {
            x: 1,
            y: 1,
            w: 3,
            h: 3,
            ink: Ink::Black
        }));
    }

    #[test]
    fn installed_source_is_checked_first_and_its_installer_id_wins() {
        // A remix keeps Snake's `defapp` (`:plisp/snake`, "Snake") and installs as `user/snake`.
        let mut src = (*snake()).clone();
        src.id = AppId::from_static("user/snake");
        src.name = "My Snake".into();
        src.check_manifest = false;
        assert_eq!(ClojureApp::check(&src), Ok(()));
        let mut svc = MemoryServices::default();
        let mut app = ClojureApp::installed(Rc::new(src.clone()));
        launch_past_help(&mut app, &mut svc);
        assert!(!app.failed(), "{}", app.error_text());
        assert_eq!(app.id().as_str(), "user/snake");
        assert_eq!(app.name(), "My Snake");
        // A built-in with the same mismatch is refused.
        src.check_manifest = true;
        assert_eq!(
            ClojureApp::check(&src),
            Err("manifest mismatch".to_string())
        );
        // An error names the namespace and the form.
        let bad = AppSource {
            files: vec![Cow::Borrowed("(ns my.snake) (def speed (nope 1))")].into(),
            app_var: Cow::Borrowed("my.snake/app"),
            check_manifest: false,
            ..src.clone()
        };
        let e = ClojureApp::check(&bad).unwrap_err();
        assert!(e.starts_with("my.snake (def speed): "), "{e}");
        assert!(e.contains("nope"), "{e}");
        // A missing app var, and a top-level loop stopped by the step budget.
        let none = AppSource {
            files: vec![Cow::Borrowed("(ns my.x)")].into(),
            app_var: Cow::Borrowed("my.x/app"),
            ..bad.clone()
        };
        assert_eq!(ClojureApp::check(&none), Err("no my.x/app".to_string()));
        // A read error names the file.
        let unread = AppSource {
            files: vec![Cow::Borrowed("(ns my.x)"), Cow::Borrowed("(def a (+ 1")].into(),
            ..none.clone()
        };
        let e = ClojureApp::check(&unread).unwrap_err();
        assert!(e.starts_with("file 2: read error"), "{e}");
        let hang = AppSource {
            files: vec![Cow::Borrowed("(ns my.h) (loop [i 0] (recur (inc i)))")].into(),
            ..none
        };
        let e = ClojureApp::check(&hang).unwrap_err();
        assert!(e.contains("step budget"), "{e}");
    }

    #[test]
    fn flatten_resolves_groups_and_checks_limits() {
        let env = Env::with_prelude();
        let v = |s: &str| eval(&read(s).unwrap(), &env).unwrap();
        let out = flatten(&v("[[:clear] [:group {:at [10 5] :clip [0 0 20 20]} [:fill 1 2 3 4] [:text 0 0 \"hi\" {:align :center :font :tiny}]] [:rect 0 0 2 2 {:ink :white}]]")).unwrap();
        assert_eq!(out[0], DrawCmd::Clear);
        assert_eq!(
            out[1],
            DrawCmd::Clip {
                x: 10,
                y: 5,
                w: 20,
                h: 20
            }
        );
        assert_eq!(
            out[2],
            DrawCmd::Fill {
                x: 11,
                y: 7,
                w: 3,
                h: 4,
                ink: Ink::Black
            }
        );
        assert!(matches!(
            out[3],
            DrawCmd::Text {
                x: 10,
                y: 5,
                font: Font::Tiny,
                align: Align::Center,
                ..
            }
        ));
        assert!(
            matches!(out[4], DrawCmd::Clip { .. }),
            "the clip is restored"
        );
        assert_eq!(
            out[5],
            DrawCmd::Rect {
                x: 0,
                y: 0,
                w: 2,
                h: 2,
                ink: Ink::White
            }
        );
        assert!(flatten(&v("[[:sparkle 1 2]]")).is_err());
        assert!(flatten(&v("[[:dither 0 0 1 1 17]]")).is_err());
        assert!(flatten(&v("(vec (repeat 513 [:clear]))")).is_err());
    }
}
