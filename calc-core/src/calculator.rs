//! The Calculator as an `App` (T3, ruling A7). Contract: docs/CONTRACTS.md §15.2, §15.3.
//!
//! A thin adapter over `Editor`. The editor keeps its own `Services` (state, clock, cancel), so the
//! `svc` arguments are unused here. Wheel share: turn as today; `Click` is the old encoder press
//! (cursor to start/end, history recall); `DoubleClick` cycles the result view (SHIFT+`=` too).
//! Keys pass through unchanged. Nothing here (or in the shell) edits the entry, `ans`, `m` or the
//! history on its own: the editor changes only on the inputs below.
use crate::app::{App, AppId};
use crate::editor::Editor;
use crate::keys::{EncoderEvent, Input};
use crate::services::Services;
use crate::view::AppView;
use crate::wheel::{Side, Wheel, WheelUse};

pub struct Calculator {
    editor: Editor,
}

impl Calculator {
    /// The shell owns off, wake and the idle clock (§20.5), so the editor's own is stopped.
    pub fn new(mut editor: Editor) -> Calculator {
        editor.set_auto_off_ms(0);
        Calculator { editor }
    }
}

impl App for Calculator {
    fn id(&self) -> AppId {
        AppId::CALCULATOR
    }
    fn name(&self) -> &str {
        "Calculator"
    }
    fn wheel_use(&self) -> WheelUse {
        WheelUse {
            turn: true,
            click: true,
            double_click: true,
        }
    }
    fn on_wheel(&mut self, ev: Wheel, _side: Side, _svc: &mut dyn Services) {
        match ev {
            Wheel::Turn(n) => {
                // REPL convention: toward the top (Turn(+n)) = older history / cursor left =
                // the old `Ccw`; Turn(-n) = newer / cursor right = the old `Cw`.
                let e = if n > 0 {
                    EncoderEvent::Ccw
                } else {
                    EncoderEvent::Cw
                };
                for _ in 0..n.unsigned_abs() {
                    self.editor.input(Input::Encoder(e));
                }
            }
            Wheel::Click => self.editor.wheel_click(),
            Wheel::DoubleClick => self.editor.cycle_view(),
        }
    }
    fn on_key(&mut self, input: Input, _svc: &mut dyn Services) {
        self.editor.input(input);
    }
    fn tick(&mut self, _svc: &mut dyn Services) {
        self.editor.tick();
    }
    fn on_suspend(&mut self, _svc: &mut dyn Services) {
        // Save now: the menu may be the last thing the user does before the battery goes.
        self.editor.flush();
        self.editor.end_fish();
    }
    fn flush(&mut self, _svc: &mut dyn Services) {
        self.editor.flush();
    }
    fn on_sleep(&mut self, _svc: &mut dyn Services) {
        self.editor.power_off();
        self.editor.end_fish();
    }
    fn on_wake(&mut self, _svc: &mut dyn Services) {
        self.editor.wake();
    }
    fn shift_latched(&self) -> bool {
        self.editor.view().shift
    }
    fn next_wake_ms(&self, now: u64) -> Option<u64> {
        self.editor.animating().then_some(now)
    }
    fn view(&self) -> AppView<'_> {
        AppView::Calculator(self.editor.view())
    }
    fn editor(&self) -> Option<&Editor> {
        Some(&self.editor)
    }
    fn editor_mut(&mut self) -> Option<&mut Editor> {
        Some(&mut self.editor)
    }
}
