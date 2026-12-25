//! Step budget, interrupt and distinct stop reasons (LIB1-T3; S-502, TB-16-F4).
//!
//! `Limits` installs a cancel hook with `Env::set_hooks`. calc-core polls the hook every
//! [`CANCEL_EVERY`] (256) evaluation steps. Each poll adds 256 to the steps of the current top-level call
//! ([`Limits::begin`] starts one), then reads the interrupt flag and the budget. Before the hook returns
//! `true` (cancel), it records the reason here, so a stop comes back as `Status::Steps` or
//! `Status::Interrupted` while calc-core's own `Error` (`Error::Eval("cancelled")`) stays as it is. A
//! script's own error stays `Status::Error`: [`Limits::take_stop`] gives `None` for it.
//!
//! **How exact the budget is.** The hook only sees every 256th step, so the count moves in steps of 256.
//! calc-core's step counter starts at 0 for each form that `calc_core::eval` evaluates, so for one form
//! the stop lands on the first multiple of 256 at or past the budget: within 256 steps after it. Two
//! limits follow from what calc-core shows (this lane does not change calc-core):
//! - For a source of several forms, the steps of a form after its last poll are not counted (at most 255
//!   per form), so the stop may land later by that much per form already evaluated. A source made only of
//!   forms shorter than 256 steps never reaches a poll: neither the budget nor a mid-call interrupt stops
//!   it (it still ends, as its forms are finite; an interrupt then stops the next call at `begin`). An
//!   exact count needs a public step reader in calc-core.
//! - A `call` that does not go through `calc_core::eval` starts from calc-core's counter where the last
//!   call left it, so the first poll may come early and the stop may land up to 255 steps before the
//!   budget.
//!
//! Cost: the hot path is calc-core's own `Cell` increment and mask test; this hook adds one saturating
//! add, one atomic swap and one compare per 256 steps.
use crate::Status;
use alloc::rc::Rc;
use portable_atomic_util::Arc;
use calc_core::env::{BusyHook, CANCEL_EVERY, CancelHook};
use core::cell::{Cell, RefCell};
use portable_atomic::{AtomicBool, Ordering};

/// What the hook and `Limits` share (one thread: plain `Cell`s).
struct Count {
    /// Steps of the current top-level call, as the hook has seen them (multiples of 256, saturating).
    used: Cell<u32>,
    /// Why the hook cancelled the current call, if it did.
    reason: Cell<Option<Status>>,
    /// A host's poll for an interrupt that arrives on its own channel (the nREPL adapter). `true` stops the call.
    poll: RefCell<Option<crate::OutPoll>>,
}

/// One instance's limits: its step budget, its interrupt flag, and the reason of the last stop.
pub struct Limits {
    budget: u32,
    flag: Arc<AtomicBool>,
    count: Rc<Count>,
}

impl Limits {
    /// Limits with `step_budget` steps per top-level call (0 = no limit).
    pub fn new(step_budget: u32) -> Limits {
        Limits {
            budget: step_budget,
            flag: Arc::new(AtomicBool::new(false)),
            count: Rc::new(Count {
                used: Cell::new(0),
                reason: Cell::new(None),
                poll: RefCell::new(None),
            }),
        }
    }

    /// Install (or remove) the host's interrupt poll, called with each cancel check (every 256 steps).
    pub fn set_poll(&self, poll: Option<crate::OutPoll>) {
        *self.count.poll.borrow_mut() = poll;
    }

    /// Install the counting cancel hook on `env` (and on every clone of it). This replaces the cancel
    /// and busy hooks that `env` had; the busy hook becomes a no-op.
    pub fn install(&self, env: &calc_core::Env) {
        let budget = self.budget;
        let flag = self.flag.clone();
        let count = self.count.clone();
        let cancel: CancelHook = Rc::new(move || {
            // Already stopped: keep the first reason, and leave a new request for the next call.
            if count.reason.get().is_some() {
                return true;
            }
            let used = count.used.get().saturating_add(CANCEL_EVERY);
            count.used.set(used);
            // An interrupt wins over the budget: it is the host's explicit request. The swap uses the
            // request up, so it stops this call only.
            if flag.swap(false, Ordering::AcqRel) {
                count.reason.set(Some(Status::Interrupted));
                return true;
            }
            if let Some(f) = count.poll.borrow().as_ref()
                && f()
            {
                count.reason.set(Some(Status::Interrupted));
                return true;
            }
            if budget != 0 && used >= budget {
                count.reason.set(Some(Status::Steps));
                return true;
            }
            false
        });
        let busy: BusyHook = Rc::new(|| {});
        env.set_hooks(cancel, busy);
    }

    /// Has the host asked for a stop? For a host function that waits: the code runs no steps meanwhile, so no cancel check comes.
    /// True means the running call is stopped as `Status::Interrupted`, and the function should return at once.
    pub fn interrupt_wanted(&self) -> bool {
        if self.count.reason.get().is_some() {
            return true;
        }
        let asked = self.flag.swap(false, Ordering::AcqRel) || self.count.poll.borrow().as_ref().is_some_and(|f| f());
        if asked {
            self.count.reason.set(Some(Status::Interrupted));
        }
        asked
    }

    /// True when this call was stopped by an interrupt or the step budget (so the error is not the code's own).
    pub fn stopped(&self) -> bool {
        self.count.reason.get().is_some()
    }

    /// Start a top-level call: the step count goes back to zero and the last reason is cleared.
    ///
    /// `Err(Status::Interrupted)` when an interrupt came while no call ran: the call must not start
    /// (`plisp.h`: "If nothing is running, the next call stops at once"). The request is used up here.
    /// Call it once per top-level `eval` or `call`, not for a nested one (it would reset the count).
    pub fn begin(&self) -> Result<(), Status> {
        self.count.used.set(0);
        self.count.reason.set(None);
        if self.flag.swap(false, Ordering::AcqRel) {
            return Err(Status::Interrupted);
        }
        Ok(())
    }

    /// Why the hook cancelled the call that just ended (`Steps` or `Interrupted`), or `None` if it did not.
    /// The interrupt request was used up when the hook stopped the call; this clears the reason, so a
    /// second `take_stop` gives `None`.
    pub fn take_stop(&self) -> Option<Status> {
        self.count.reason.take()
    }

    /// The steps the hook counted for the current (or last) top-level call: a multiple of 256, the steps
    /// at the last poll. For tests and reports.
    pub fn used(&self) -> u32 {
        self.count.used.get()
    }

    /// The step budget per top-level call (0 = no limit).
    pub fn budget(&self) -> u32 {
        self.budget
    }

    /// The cross-thread handle to this instance's interrupt flag.
    pub fn interrupter(&self) -> Interrupter {
        Interrupter {
            flag: self.flag.clone(),
        }
    }
}

/// Stops an instance's running call from any thread (`plisp_interrupter_*`). Reference counted (the C
/// layer's `plisp_interrupter*` is an `Arc` of the same flag), so it stays valid after the instance is
/// freed, and firing it then does nothing. Cheap to clone; `Send + Sync`.
#[derive(Clone)]
pub struct Interrupter {
    flag: Arc<AtomicBool>,
}

impl Interrupter {
    /// Stop the running call within 256 steps, or the next call at once if none runs. One atomic store:
    /// safe from a signal handler (`plisp_interrupter_fire`).
    pub fn interrupt(&self) {
        self.flag.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::{Interrupter, Limits};
    use crate::Status;

    #[test]
    fn interrupter_crosses_threads() {
        fn send_sync<T: Send + Sync>() {}
        send_sync::<Interrupter>();
    }

    #[test]
    fn an_interrupt_between_calls_stops_the_next_call_once() {
        let l = Limits::new(0);
        l.interrupter().interrupt();
        assert_eq!(l.begin(), Err(Status::Interrupted));
        assert_eq!(l.begin(), Ok(()));
    }

    #[test]
    fn an_interrupter_outlives_its_instance() {
        let l = Limits::new(0);
        let i = l.interrupter();
        drop(l);
        i.interrupt();
    }
}
