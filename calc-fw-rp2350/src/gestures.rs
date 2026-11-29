//! The queue between the 1 ms recognizer task and the main loop (pure, host-tested).
//!
//! While `main` is busy (a long evaluation) gestures pile up, so the queue must never lose the ones
//! the shell cannot do without, and must not replay minutes of old turns afterwards:
//!
//! * Every gesture carries its wheel's side (CADR-0106 decision 4).
//! * `Turn`s are coalesced: a `Turn` right behind a queued `Turn` of the same side is summed into it.
//! * `PressStart`, `PressEnd`, `LongPress` and `LongPressRelease` are critical. When the queue is
//!   full any new gesture evicts the oldest non-critical one; with none queued, a critical
//!   gesture evicts the oldest critical one and a non-critical gesture is dropped.
//! * `purge_before_long` drops the non-critical gestures queued before the first `LongPress`:
//!   called when that long press cancelled an evaluation (A4), so the turns and clicks made while
//!   the device was busy are not replayed into the Calculator.
use calc_core::wheel::{Gesture, Side};

pub const CAP: usize = 32;

fn critical(g: &Gesture) -> bool {
    matches!(
        g,
        Gesture::PressStart
            | Gesture::PressEnd
            | Gesture::LongPress
            | Gesture::LongPressRelease { .. }
    )
}

pub struct GestureQueue {
    buf: [(Side, Gesture); CAP],
    len: usize,
}

impl Default for GestureQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl GestureQueue {
    pub const fn new() -> Self {
        GestureQueue {
            buf: [(Side::Right, Gesture::PressEnd); CAP],
            len: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn remove(&mut self, i: usize) {
        self.buf.copy_within(i + 1..self.len, i);
        self.len -= 1;
    }

    pub fn push(&mut self, side: Side, g: Gesture) {
        if let Gesture::Turn(n) = g
            && self.len > 0
            && let (last, Gesture::Turn(m)) = self.buf[self.len - 1]
            && last == side
        {
            match m.saturating_add(n) {
                0 => self.len -= 1,
                s => self.buf[self.len - 1] = (side, Gesture::Turn(s)),
            }
            return;
        }
        if self.len == CAP {
            // Make room: the oldest non-critical gesture goes (new input beats old input). With
            // none left, only a critical gesture may push the oldest critical one out.
            match (0..self.len).find(|&i| !critical(&self.buf[i].1)) {
                Some(i) => self.remove(i),
                None if critical(&g) => self.remove(0),
                None => return,
            }
        }
        self.buf[self.len] = (side, g);
        self.len += 1;
    }

    pub fn pop(&mut self) -> Option<(Side, Gesture)> {
        if self.len == 0 {
            return None;
        }
        let g = self.buf[0];
        self.remove(0);
        Some(g)
    }

    /// A `LongPress` is waiting.
    pub fn has_long(&self) -> bool {
        self.buf[..self.len].iter().any(|(_, g)| *g == Gesture::LongPress)
    }

    /// Drop the non-critical gestures queued before the first `LongPress`.
    pub fn purge_before_long(&mut self) {
        let Some(at) = self.buf[..self.len]
            .iter()
            .position(|(_, g)| *g == Gesture::LongPress)
        else {
            return;
        };
        let mut i = 0;
        let mut end = at;
        while i < end {
            if critical(&self.buf[i].1) {
                i += 1;
            } else {
                self.remove(i);
                end -= 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain(q: &mut GestureQueue) -> std::vec::Vec<Gesture> {
        std::iter::from_fn(|| q.pop()).map(|(_, g)| g).collect()
    }

    #[test]
    fn turns_coalesce_and_cancel_out() {
        let mut q = GestureQueue::new();
        for n in [1, 2, -1] {
            q.push(Side::Right, Gesture::Turn(n));
        }
        assert_eq!(drain(&mut q), [Gesture::Turn(2)]);
        q.push(Side::Right, Gesture::Turn(3));
        q.push(Side::Right, Gesture::Turn(-3));
        assert!(q.is_empty());
        q.push(Side::Right, Gesture::Turn(1));
        q.push(Side::Right, Gesture::Click);
        q.push(Side::Right, Gesture::Turn(1));
        assert_eq!(q.len(), 3, "a click between turns keeps their order");
    }

    #[test]
    fn a_flood_of_turns_and_clicks_never_loses_the_long_press() {
        let mut q = GestureQueue::new();
        q.push(Side::Right, Gesture::PressStart);
        for i in 0..1000 {
            q.push(Side::Right, if i % 2 == 0 {
                Gesture::Click
            } else {
                Gesture::Turn(1)
            });
            q.push(Side::Right, Gesture::HoldCharge((i % 9) as u8));
        }
        assert_eq!(q.len(), CAP);
        q.push(Side::Right, Gesture::LongPress);
        q.push(Side::Right, Gesture::Turn(4));
        q.push(Side::Right, Gesture::LongPressRelease { turned: 4 });
        q.push(Side::Right, Gesture::PressEnd);
        let all = drain(&mut q);
        assert_eq!(
            all[0],
            Gesture::PressStart,
            "the oldest critical one survives"
        );
        let tail = &all[all.len() - 4..];
        assert_eq!(
            tail,
            [
                Gesture::LongPress,
                Gesture::Turn(4),
                Gesture::LongPressRelease { turned: 4 },
                Gesture::PressEnd
            ]
        );
    }

    #[test]
    fn a_full_queue_of_critical_gestures_drops_the_oldest() {
        let mut q = GestureQueue::new();
        for _ in 0..CAP {
            q.push(Side::Right, Gesture::PressStart);
        }
        q.push(Side::Right, Gesture::LongPress);
        assert_eq!(q.len(), CAP);
        assert!(q.has_long());
        q.push(Side::Right, Gesture::Click); // not critical: dropped
        assert_eq!(drain(&mut q).last(), Some(&Gesture::LongPress));
    }

    #[test]
    fn purge_drops_stale_input_but_not_signals_or_what_follows() {
        let mut q = GestureQueue::new();
        for g in [
            Gesture::PressStart,
            Gesture::Turn(5),
            Gesture::Click,
            Gesture::HoldCharge(1),
            Gesture::PressStart,
            Gesture::LongPress,
            Gesture::Turn(2),
            Gesture::Click,
        ] {
            q.push(Side::Right, g);
        }
        q.purge_before_long();
        assert_eq!(
            drain(&mut q),
            [
                Gesture::PressStart,
                Gesture::PressStart,
                Gesture::LongPress,
                Gesture::Turn(2),
                Gesture::Click
            ]
        );
        q.purge_before_long(); // no long press: nothing happens
        q.push(Side::Right, Gesture::Click);
        q.purge_before_long();
        assert_eq!(q.len(), 1);
        assert!(!q.has_long());
    }

    /// CADR-0106 decision 4: a turn joins only the turn just before it, and only of its own side.
    #[test]
    fn turns_of_two_wheels_never_join_and_keep_their_order() {
        use Side::{Left, Right};
        let mut q = GestureQueue::new();
        for (s, n) in [(Left, 1), (Left, 2), (Right, 5), (Left, 1), (Right, -5)] {
            q.push(s, Gesture::Turn(n));
        }
        let all: std::vec::Vec<_> = std::iter::from_fn(|| q.pop()).collect();
        let want = [(Left, 3), (Right, 5), (Left, 1), (Right, -5)];
        assert_eq!(all, want.map(|(s, n)| (s, Gesture::Turn(n))));
    }

    #[test]
    fn a_long_press_of_either_wheel_counts_and_keeps_its_side() {
        let mut q = GestureQueue::new();
        q.push(Side::Right, Gesture::Click);
        q.push(Side::Left, Gesture::LongPress);
        assert!(q.has_long());
        q.purge_before_long();
        assert_eq!(q.pop(), Some((Side::Left, Gesture::LongPress)));
        assert!(!q.has_long());
    }
}
