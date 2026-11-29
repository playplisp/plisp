//! The C-cancel rule as a pure state machine (docs/CONTRACTS.md §14.10), so it is unit-tested on
//! the host. `CScan` (fwsvc.rs) feeds it one C-key sample per millisecond while an evaluation runs.
//!
//! A cancel needs a C press EDGE (up, then down for `debounce` samples) that happens AFTER the
//! evaluation started. A C that was already down when the evaluation started (the user is
//! holding it, or the press that is being delivered as an input right now) never cancels, and
//! so never opens the main loop's swallow window that would eat the next real C press.
pub struct CancelEdge {
    debounce: u8,
    low: u8,
    /// A sample has been taken since the evaluation started.
    started: bool,
    /// C has been seen up since the evaluation started, so a press now is a new edge.
    armed: bool,
}

impl CancelEdge {
    pub const fn new(debounce: u8) -> Self {
        CancelEdge {
            debounce,
            low: 0,
            started: false,
            armed: false,
        }
    }

    /// No evaluation is running: forget everything.
    pub fn idle(&mut self) {
        self.low = 0;
        self.started = false;
        self.armed = false;
    }

    /// One sample while an evaluation runs; `down` = the C key reads pressed. Returns true while
    /// a cancel is requested.
    pub fn sample(&mut self, down: bool) -> bool {
        if !self.started {
            self.started = true;
            self.armed = !down;
            self.low = 0;
        }
        if down {
            if self.armed {
                self.low = self.low.saturating_add(1);
            }
        } else {
            self.armed = true;
            self.low = 0;
        }
        self.armed && self.low >= self.debounce
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(e: &mut CancelEdge, samples: &[bool]) -> bool {
        samples.iter().fold(false, |_, s| e.sample(*s))
    }

    #[test]
    fn a_press_after_the_start_cancels_once_debounced() {
        let mut e = CancelEdge::new(3);
        assert!(!run(&mut e, &[false, false, true, true]));
        assert!(e.sample(true));
    }

    #[test]
    fn a_bounce_does_not_cancel() {
        let mut e = CancelEdge::new(3);
        assert!(!run(&mut e, &[false, true, false, true, false, true, true]));
    }

    #[test]
    fn a_c_already_held_at_the_start_never_cancels_however_long() {
        let mut e = CancelEdge::new(3);
        assert!(!run(&mut e, &[true; 5000]));
    }

    #[test]
    fn a_held_c_cancels_only_after_a_release_and_a_new_press() {
        let mut e = CancelEdge::new(3);
        assert!(!run(&mut e, &[true; 10]));
        assert!(!run(&mut e, &[false, false]));
        assert!(run(&mut e, &[true, true, true]));
    }

    #[test]
    fn idle_resets_so_the_next_evaluation_starts_fresh() {
        let mut e = CancelEdge::new(3);
        assert!(run(&mut e, &[false, true, true, true]));
        e.idle();
        // The next evaluation starts with C still down: no cancel.
        assert!(!run(&mut e, &[true, true, true, true]));
    }
}
