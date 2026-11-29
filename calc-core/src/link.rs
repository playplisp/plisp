//! One side of a link between two calculators (CADR-0182, `docs/CONTRACTS.md` §20.8). A host (calc-sim, the
//! embed) makes a `Link` for its calculator and gives it to the shell; it carries the frames to the other side's
//! `Link` with `take_outgoing` and `put_incoming`, in order and none lost. The front app with `:link` in `:uses`
//! opens it; the link is up while both sides have the same app open.
//!
//! The rules (CADR-0182 decision 3): at most `MAX_WAITING` values wait to go (one more is refused, `Full`), at
//! most `MAX_PER_SECOND` sends a second (`TooFast`), at most `MAX_BYTES` a value (`TooBig`), and a side whose app
//! has `MAX_WAITING` values it has not taken takes the link down rather than lose one.
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

/// The most bytes of one value, printed.
pub const MAX_BYTES: usize = 512;
/// The values that may wait, each way and on each side.
pub const MAX_WAITING: usize = 16;
/// The most sends in any one second.
pub const MAX_PER_SECOND: usize = 40;

/// Which side of a link this is. `A` opened it, and hosts a real-time match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    A,
    B,
}

impl Role {
    pub const fn keyword(self) -> &'static str {
        match self {
            Role::A => "a",
            Role::B => "b",
        }
    }
}

/// What goes between the two sides. The host carries each one as it is, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// This side's front app with `:link` is this app id.
    Open(String),
    /// This side has no such app now, or it gave up the link.
    Close,
    /// One value, printed.
    Data(Vec<u8>),
}

/// Why a send was refused. The value did not go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    Full,
    TooBig,
    TooFast,
    Down,
}

impl Refused {
    pub const fn reason(self) -> &'static str {
        match self {
            Refused::Full => "full",
            Refused::TooBig => "too-big",
            Refused::TooFast => "too-fast",
            Refused::Down => "down",
        }
    }
}

/// A change the app hears about, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    Up(Role),
    Data(Vec<u8>),
    Down,
}

#[derive(Debug)]
struct Side {
    role: Role,
    /// This side's open app.
    mine: Option<String>,
    /// The other side's open app, as its last frame said.
    theirs: Option<String>,
    up: bool,
    outgoing: VecDeque<Frame>,
    /// The values sent but not taken by the host yet.
    data_out: usize,
    heard: VecDeque<Heard>,
    /// The values in `heard` the app has not taken.
    data_in: usize,
    /// The times of the last sends, for `MAX_PER_SECOND`.
    sent_at: VecDeque<u64>,
}

/// One side of a link. Clones share it: the host keeps one, the shell another.
#[derive(Debug, Clone)]
pub struct Link(Rc<RefCell<Side>>);

impl Link {
    pub fn new(role: Role) -> Link {
        Link(Rc::new(RefCell::new(Side {
            role,
            mine: None,
            theirs: None,
            up: false,
            outgoing: VecDeque::new(),
            data_out: 0,
            heard: VecDeque::new(),
            data_in: 0,
            sent_at: VecDeque::new(),
        })))
    }

    /// Two sides joined in one process (calc-sim desktop, tests): `carry` moves the frames.
    pub fn pair() -> (Link, Link) {
        (Link::new(Role::A), Link::new(Role::B))
    }

    pub fn role(&self) -> Role {
        self.0.borrow().role
    }

    pub fn is_up(&self) -> bool {
        self.0.borrow().up
    }

    /// The front app `app` (with `:link`) takes the link. Opening the same app again does nothing.
    pub fn open(&self, app: &str) {
        let mut s = self.0.borrow_mut();
        if s.mine.as_deref() == Some(app) {
            return;
        }
        if s.mine.is_some() {
            s.go_down();
            s.outgoing.push_back(Frame::Close);
        }
        s.mine = Some(app.into());
        s.outgoing.push_back(Frame::Open(app.into()));
        s.check_up();
    }

    /// The app leaves the front, ends, fails or sleeps.
    pub fn close(&self) {
        let mut s = self.0.borrow_mut();
        let was = s.mine.take();
        s.go_down();
        // Nothing heard before reaches a later app.
        s.heard.clear();
        s.data_in = 0;
        if was.is_none() {
            return;
        }
        // An Open the host has not carried yet is taken back, so open and close do not pile up.
        if matches!(s.outgoing.back(), Some(Frame::Open(_))) {
            s.outgoing.pop_back();
        } else {
            s.outgoing.push_back(Frame::Close);
        }
    }

    /// Send one printed value at `now_ms`.
    pub fn send(&self, bytes: Vec<u8>, now_ms: u64) -> Result<(), Refused> {
        let mut s = self.0.borrow_mut();
        if !s.up {
            return Err(Refused::Down);
        }
        if bytes.len() > MAX_BYTES {
            return Err(Refused::TooBig);
        }
        if s.data_out >= MAX_WAITING {
            return Err(Refused::Full);
        }
        while s
            .sent_at
            .front()
            .is_some_and(|t| now_ms.saturating_sub(*t) >= 1000)
        {
            s.sent_at.pop_front();
        }
        if s.sent_at.len() >= MAX_PER_SECOND {
            return Err(Refused::TooFast);
        }
        s.sent_at.push_back(now_ms);
        s.data_out += 1;
        s.outgoing.push_back(Frame::Data(bytes));
        Ok(())
    }

    /// The next thing the app hears.
    pub fn take_heard(&self) -> Option<Heard> {
        let mut s = self.0.borrow_mut();
        let h = s.heard.pop_front()?;
        if matches!(h, Heard::Data(_)) {
            s.data_in -= 1;
        }
        Some(h)
    }

    /// For the host: the next frame to carry to the other side.
    pub fn take_outgoing(&self) -> Option<Frame> {
        let mut s = self.0.borrow_mut();
        let f = s.outgoing.pop_front()?;
        if matches!(f, Frame::Data(_)) {
            s.data_out -= 1;
        }
        Some(f)
    }

    /// For the host: a frame the other side sent.
    pub fn put_incoming(&self, frame: Frame) {
        let mut s = self.0.borrow_mut();
        match frame {
            Frame::Open(app) => {
                s.go_down();
                s.theirs = Some(app);
                s.check_up();
            }
            Frame::Close => {
                s.theirs = None;
                s.go_down();
            }
            Frame::Data(bytes) => {
                if !s.up {
                    return; // sent before a Close this side has seen; the match is over
                }
                if s.data_in >= MAX_WAITING {
                    // Never lose one: the link goes down on both sides instead.
                    s.go_down();
                    s.theirs = None;
                    s.mine = None;
                    s.outgoing.push_back(Frame::Close);
                    return;
                }
                s.data_in += 1;
                s.heard.push_back(Heard::Data(bytes));
            }
        }
    }

    /// For calc-sim and tests: carry every frame both ways.
    pub fn carry(a: &Link, b: &Link) {
        loop {
            let mut moved = false;
            while let Some(f) = a.take_outgoing() {
                b.put_incoming(f);
                moved = true;
            }
            while let Some(f) = b.take_outgoing() {
                a.put_incoming(f);
                moved = true;
            }
            if !moved {
                return;
            }
        }
    }
}

impl Side {
    fn check_up(&mut self) {
        if !self.up && self.mine.is_some() && self.mine == self.theirs {
            self.up = true;
            let r = self.role;
            self.heard.push_back(Heard::Up(r));
        }
    }

    fn go_down(&mut self) {
        if self.up {
            self.up = false;
            // What waits to go would arrive after the other side's Close: drop it with the match.
            self.outgoing.retain(|f| !matches!(f, Frame::Data(_)));
            self.data_out = 0;
            self.sent_at.clear();
            self.heard.push_back(Heard::Down);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn heard(l: &Link) -> Vec<Heard> {
        core::iter::from_fn(|| l.take_heard()).collect()
    }

    #[test]
    fn up_when_both_have_the_same_app_and_values_go_in_order() {
        let (a, b) = Link::pair();
        a.open("user/paddle");
        Link::carry(&a, &b);
        assert!(!a.is_up());
        assert_eq!(a.send(vec![1], 0), Err(Refused::Down));
        b.open("user/other");
        Link::carry(&a, &b);
        assert!(!a.is_up(), "another app");
        b.open("user/paddle");
        Link::carry(&a, &b);
        assert_eq!(heard(&a), [Heard::Up(Role::A)]);
        assert_eq!(heard(&b), [Heard::Up(Role::B)]);
        a.send(vec![1], 0).unwrap();
        a.send(vec![2], 0).unwrap();
        Link::carry(&a, &b);
        assert_eq!(heard(&b), [Heard::Data(vec![1]), Heard::Data(vec![2])]);
        b.close();
        Link::carry(&a, &b);
        assert_eq!(heard(&a), [Heard::Down]);
        assert_eq!(heard(&b), [], "the side that closes hears nothing more");
    }

    #[test]
    fn a_full_queue_refuses_and_an_overflow_takes_it_down() {
        let (a, b) = Link::pair();
        a.open("x/y");
        b.open("x/y");
        Link::carry(&a, &b);
        let (_, _) = (heard(&a), heard(&b));
        assert_eq!(a.send(vec![0; MAX_BYTES + 1], 0), Err(Refused::TooBig));
        for i in 0..MAX_WAITING {
            a.send(vec![i as u8], 0).unwrap();
        }
        assert_eq!(a.send(vec![9], 0), Err(Refused::Full));
        Link::carry(&a, &b);
        // B's app took none: one more takes the link down on both sides, and none was lost before.
        a.send(vec![99], 0).unwrap();
        Link::carry(&a, &b);
        let got = heard(&b);
        assert_eq!(got.len(), MAX_WAITING + 1);
        assert_eq!(got.last(), Some(&Heard::Down));
        assert_eq!(heard(&a), [Heard::Down]);
        assert!(!a.is_up() && !b.is_up());
    }

    #[test]
    fn leaving_and_coming_back_does_not_pile_up_and_forgets_what_was_heard() {
        let (a, b) = Link::pair();
        for _ in 0..100 {
            a.open("x/y");
            a.close();
        }
        assert_eq!(a.take_outgoing(), None);
        a.open("x/y");
        b.open("x/y");
        Link::carry(&a, &b);
        for i in 0..=MAX_WAITING {
            a.send(vec![i as u8], 0).unwrap();
            Link::carry(&a, &b);
        }
        assert!(!b.is_up(), "overflow");
        b.close();
        assert_eq!(b.take_heard(), None);
    }

    #[test]
    fn at_most_forty_a_second() {
        let (a, b) = Link::pair();
        a.open("x/y");
        b.open("x/y");
        Link::carry(&a, &b);
        for i in 0..MAX_PER_SECOND as u64 {
            a.send(vec![1], i * 10).unwrap();
            Link::carry(&a, &b);
            let _ = heard(&b);
        }
        assert_eq!(a.send(vec![1], 500), Err(Refused::TooFast));
        assert_eq!(
            a.send(vec![1], 1000),
            Ok(()),
            "the first one is a second old"
        );
    }
}
