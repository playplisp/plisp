//! The `App` trait and app identity. Contract: docs/CONTRACTS.md §15.3. Lead-owned, frozen.
//!
//! Rust apps (Calculator, Preferences, About) implement `App`; the shell owns them. The trait is
//! shaped so a Clojure host can implement it later (ruling A1). Apps never see the pins or a long
//! press; they get `Wheel` events and raw `Input`s.
use crate::declared_keys::DeclaredKeys;
use crate::editor::Editor;
use crate::keys::Input;
use crate::services::{SaveError, Services};
use crate::view::AppView;
use crate::wheel::{Side, Wheel, WheelUse};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

/// A stable app name such as `system/calculator`. The whole `system/` prefix is reserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AppId(pub &'static str);

impl AppId {
    pub const CALCULATOR: AppId = AppId("system/calculator");
    pub const PREFERENCES: AppId = AppId("system/preferences");
    pub const ABOUT: AppId = AppId("system/about");

    /// An id from a static string, at compile time. The B4 form of `AppId` keeps this
    /// constructor (CADR-0066 Decision 1), so callers that use it need no change then.
    pub const fn from_static(s: &'static str) -> AppId {
        AppId(s)
    }

    /// The id text, such as `system/calculator`. Use this, not `.0`: CADR-0066 Decision 1 makes
    /// `AppId` an inline string, and the field goes. The text borrows from the id, as it will
    /// then, so a caller that keeps it past the call keeps the `AppId` (it is `Copy`) instead.
    pub fn as_str(&self) -> &str {
        self.0
    }

    /// True for any name in the reserved `system/` namespace. The shell refuses to register a
    /// non-system app under such a name (so nothing can pose as About).
    pub fn is_reserved(self) -> bool {
        self.0.starts_with("system/")
    }
}

/// A sound a Clojure app asks for with an effect (`docs/design/clojure-apps.md` §3.6). One song and
/// one effect over it play at a time, so only the newest of each is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppSound {
    /// `[:sfx id]`: a named sound of the host's bank (`calc_audio::sfx`).
    Sfx(String),
    /// `[:chip/song song]`: the song's SNG1 bytes (`docs/CONTRACTS.md` §19.10). The song is a map
    /// (`defsong`) or text (`song_text`).
    Song(Vec<u8>),
    /// `[:chip/off]`, or the app left the screen: stop what it plays.
    Stop,
}

/// What an app with `:uses #{:eval}` asks the person's evaluator for (§20.2). `id` is the app's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalRequest {
    /// `[:eval/start id src opts]`. `bind`: the answer becomes `ans` and `*1` to `*3` (`:bind?` in
    /// `opts`, default true).
    Start { id: i64, src: String, bind: bool },
    /// `[:eval/cancel id]`.
    Cancel { id: i64 },
}

/// How an evaluation ended (§20.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalAnswer {
    /// `[:eval/done id {:printed :vars}]`. `approx`: the value is approximate (`:approx?` in the map).
    /// `ans`: the printed `ans`, `None` before the first answer. `memory_nonzero`: as
    /// `editor::View`. The host makes `:vars` of the last two.
    Done {
        printed: String,
        approx: bool,
        ans: Option<String>,
        memory_nonzero: Option<bool>,
    },
    /// `[:eval/error id {:message}]`: the text of `crate::Error`.
    Error(String),
    /// `[:eval/cancelled id]`.
    Cancelled,
}

/// One app. All methods are called by the shell on its own thread of control; none may block.
pub trait App {
    fn id(&self) -> AppId;
    /// The menu name ("Calculator", "Preferences", "About").
    fn name(&self) -> &str;
    /// Which wheel gestures the app handles (tells the recognizer how soon clicks may fire).
    fn wheel_use(&self) -> WheelUse;
    /// A turn, click or double click, and the wheel it came from. Only gestures the app declared in
    /// `wheel_use` arrive. An app that ignores `side` follows both wheels (CADR-0106).
    fn on_wheel(&mut self, ev: Wheel, side: Side, svc: &mut dyn Services);
    /// A keypad input (`Key`, `KeyDown`/`KeyUp`, `Hold`, `Text`; encoder inputs are not sent here).
    /// The shell times a held C (off) and gives an app a short C as `Input::Key(Key::C)`; plain `C` in
    /// the menu goes to the Calculator (§15.2).
    fn on_key(&mut self, input: Input, svc: &mut dyn Services);
    /// Called every `FRAME_MS`-ish by the shell (more often is allowed); time comes from
    /// `svc.now_ms()`. The Calculator forwards to `Editor::tick` (auto-off, cue).
    fn tick(&mut self, svc: &mut dyn Services);
    /// The app is leaving the foreground (menu opened, or another app launched). Save state.
    fn on_suspend(&mut self, _svc: &mut dyn Services) {}
    /// The app is back in the foreground.
    fn on_resume(&mut self, _svc: &mut dyn Services) {}
    /// The shell took SHIFT+0 while this app is in front and changed the Sound preference. The app
    /// forgets a SHIFT it saw; the 0 does not reach it.
    fn on_mute(&mut self, _svc: &mut dyn Services) {}
    /// Save whatever is not saved yet, and go on (`Shell::flush`).
    fn flush(&mut self, _svc: &mut dyn Services) {}
    /// The device goes off (hold C, auto-off), with this app in front or resident: save. The app is
    /// not suspended, and it comes back as it was.
    fn on_sleep(&mut self, _svc: &mut dyn Services) {}
    /// The device is on again. The input that woke it reaches no app.
    fn on_wake(&mut self, _svc: &mut dyn Services) {}
    /// SHIFT is latched for the next key (the Calculator): SHIFT then C is then one press, not the
    /// start of a hold, and SHIFT then 0 mutes.
    fn shift_latched(&self) -> bool {
        false
    }
    /// What to draw. Pure; called after every input and tick.
    fn view(&self) -> AppView<'_>;
    /// The device time of the next tick that can change this app's screen, or `None` when only
    /// input changes it (CADR-0066 Decision 3). Targets keep repainting while it is `Some`. The
    /// Rust apps keep the default.
    fn next_wake_ms(&self, _now: u64) -> Option<u64> {
        None
    }
    /// The next sound the app asked for since the last call: the song (or stop), then the effect
    /// (CADR-0023's pull queue, for apps). A host calls until `None`.
    /// The shell hands the front app's to the host.
    fn take_sound(&mut self) -> Option<AppSound> {
        None
    }
    /// The next evaluation the app asked for (§20.2), oldest first. The shell takes all of them
    /// after each call of the front app and answers each with `on_eval`. Apps that do not evaluate
    /// keep the default.
    fn take_eval(&mut self) -> Option<EvalRequest> {
        None
    }
    /// The answer to the request with this id (§20.2).
    fn on_eval(&mut self, _id: i64, _answer: EvalAnswer, _svc: &mut dyn Services) {}
    /// The person's printed `ans` and whether `m` is not zero (`:vars`, §20.2), as they are now. The shell
    /// gives them before `on_resume` and before each `on_eval`.
    fn set_eval_vars(&mut self, _ans: Option<&str>, _memory_nonzero: Option<bool>) {}
    /// The keys and the reason of the newest refused save, once: for the shell's notice (CADR-0058).
    fn take_refused(&mut self) -> Option<(Vec<String>, SaveError)> {
        None
    }
    /// True once the app failed and takes nothing more.
    fn failed(&self) -> bool {
        false
    }
    /// Try the refused writes once more: the app's state is about to go.
    fn retry_saves(&mut self, _svc: &mut dyn Services) {}
    /// Turn the app's demo on or off (CADR-0105): its own player plays it until a person's input.
    /// Returns true if it is on now; an app with no player stays off.
    fn set_demo(&mut self, _on: bool, _svc: &mut dyn Services) -> bool {
        false
    }
    /// True while the app's demo plays.
    fn demo_on(&self) -> bool {
        false
    }
    /// The keys the app says it uses (CADR-0114), once it has loaded; `None`: it says nothing.
    fn declared_keys(&self) -> Option<Rc<DeclaredKeys>> {
        None
    }
    /// True while the app's instructions screen shows (CADR-0091).
    fn showing_help(&self) -> bool {
        false
    }
    /// The link to another calculator, while this app is in front and awake (CADR-0182); `None`: it
    /// gives the link back. Default: nothing.
    fn set_link(&mut self, _link: Option<crate::link::Link>) {}
    /// `true` when the app is at its top level (§15.9 rule 12). For a non-Calculator app the
    /// shell then treats a short C as "back to the Calculator" and does not deliver it; otherwise
    /// C is delivered as `Input::Key(Key::C)` so the app can back out one level. Default: `true`.
    fn at_root(&self) -> bool {
        true
    }
    /// (M2, additive) The Calculator's editor, so hosts can flush it or read the entry; `None` for
    /// every other app. Lets `SimDevice` and `calc-host` reach the calculator through the shell.
    fn editor(&self) -> Option<&Editor> {
        None
    }
    fn editor_mut(&mut self) -> Option<&mut Editor> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::AppId;

    // CADR-0066 Decision 1: the API that survives the inline type. No behaviour changes here.
    #[test]
    fn from_static_and_as_str_round_trip() {
        const SNAKE: AppId = AppId::from_static("plisp/snake");
        assert_eq!(SNAKE.as_str(), "plisp/snake");
        assert_eq!(AppId::CALCULATOR.as_str(), "system/calculator");
        assert_eq!(AppId::from_static("system/about"), AppId::ABOUT);
        assert!(AppId::PREFERENCES.is_reserved());
        assert!(!SNAKE.is_reserved());
    }
}
