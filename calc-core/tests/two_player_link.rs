//! Paddle and Flameball played by two calculators through `calc_core::link` and `plisp.live`
//! (CADR-0183, CONTRACTS.md §20.9). Side :a (the host) runs the match; side :b (the guest) sends
//! its moves and shows the host's snapshots, from its own end of the court.
use calc_core::MemoryServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::keys::{Input, Key};
use calc_core::link::Link;
use calc_core::value::Value;
use std::borrow::Cow;
use std::rc::Rc;

fn launch(id: &'static str, name: &'static str, var: &'static str, src: &'static str) -> ClojureApp {
    let src = if calc_core::expand::mentions_macros(src) {
        Cow::Owned(calc_core::expand::expand_source(src).expect(id))
    } else {
        Cow::Borrowed(src)
    };
    ClojureApp::installed(Rc::new(AppSource {
        id: AppId::from_static(id),
        name: Cow::Borrowed(name),
        files: vec![src].into(),
        app_var: Cow::Borrowed(var),
        screen: (128, 64),
        check_manifest: true,
    }))
}

fn paddle() -> ClojureApp {
    launch("plisp/paddle", "Paddle", "plisp.paddle/paddle", include_str!("../../apps/paddle/src/plisp/paddle.clj"))
}

fn flameball() -> ClojureApp {
    let src = include_str!("../../apps/flameball/src/plisp/flameball.clj");
    launch("plisp/flameball", "Flameball", "plisp.flameball/flameball", src)
}

fn val(a: &ClojureApp, path: &str) -> Value {
    assert_eq!(a.error_text(), "");
    let mut v = a.model().unwrap().clone();
    for k in path.split('.') {
        v = ClojureApp::get(&v, k).unwrap_or(Value::Nil);
    }
    v
}

fn get(a: &ClojureApp, path: &str) -> String {
    calc_core::printer::print(&val(a, path))
}

fn int(a: &ClojureApp, path: &str) -> i64 {
    match val(a, path) {
        Value::Int(n) => n,
        other => panic!("{path}: {other:?}"),
    }
}

struct Pair {
    a: ClojureApp,
    b: ClojureApp,
    la: Link,
    lb: Link,
    svc: MemoryServices,
}

impl Pair {
    fn new(a: ClojureApp, b: ClojureApp) -> Pair {
        let mut svc = MemoryServices::default();
        svc.tick(1000);
        let (la, lb) = Link::pair();
        let (mut a, mut b) = (a, b);
        a.on_resume(&mut svc);
        b.on_resume(&mut svc);
        // The first key closes the instructions.
        a.on_key(Input::Key(Key::Eq), &mut svc);
        b.on_key(Input::Key(Key::Eq), &mut svc);
        a.set_link(Some(la.clone()));
        b.set_link(Some(lb.clone()));
        let mut p = Pair { a, b, la, lb, svc };
        p.run(200);
        p
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            Link::carry(&self.la, &self.lb);
            self.a.tick(&mut self.svc);
            self.b.tick(&mut self.svc);
        }
    }

    /// `ms` of play, a frame at a time.
    fn run(&mut self, ms: u64) {
        for _ in 0..ms / 25 {
            self.svc.tick(25);
            self.settle();
        }
    }

    fn key(&mut self, guest: bool, input: Input) {
        let app = if guest { &mut self.b } else { &mut self.a };
        app.on_key(input, &mut self.svc);
        self.settle();
    }
}

#[test]
fn paddle_over_the_link_the_guest_starts_moves_and_sees_one_match() {
    let mut p = Pair::new(paddle(), paddle());
    assert_eq!((get(&p.a, "link"), get(&p.b, "link")), (":host".into(), ":guest".into()));
    assert_eq!((get(&p.a, "state"), get(&p.b, "state")), (":ready".into(), ":ready".into()));
    // A turn on the host's title chooses nothing and starts nothing while linked.
    p.key(false, Input::Encoder(calc_core::keys::EncoderEvent::Ccw));
    p.run(100);
    assert_eq!((get(&p.a, "state"), get(&p.a, "players")), (":ready".into(), "1".into()));
    // The guest's = starts the match on the host, and the guest follows.
    p.key(true, Input::Key(Key::Eq));
    p.run(100);
    assert_eq!((get(&p.a, "state"), get(&p.b, "state")), (":playing".into(), ":playing".into()));
    // The guest holds a key of the top half: its paddle goes up, and the host's right paddle with it.
    let mid = int(&p.b, "py");
    p.key(true, Input::Key(Key::Digit(8)));
    p.run(200);
    p.key(true, Input::KeyUp(Key::Digit(8)));
    p.run(200);
    assert!(int(&p.b, "py") < mid, "the guest's paddle went up");
    assert!((int(&p.a, "cy") - int(&p.b, "py")).abs() <= 16, "the host has it where the guest has it");
    // The guest holds a key, the host pauses, the guest lets go, the host resumes: the host's copy
    // of the guest's paddle does not carry on moving.
    p.key(true, Input::Key(Key::Digit(2)));
    p.run(100);
    p.key(false, Input::Key(Key::Eq));
    p.run(100);
    assert_eq!((get(&p.a, "state"), get(&p.b, "state")), (":paused".into(), ":paused".into()));
    p.key(true, Input::KeyUp(Key::Digit(2)));
    p.run(100);
    p.key(false, Input::Key(Key::Eq));
    p.run(300);
    assert_eq!(get(&p.a, "state"), ":playing");
    assert_eq!(int(&p.a, "cv"), 0, "the guest's paddle is still on the host");
    assert!((int(&p.a, "cy") - int(&p.b, "py")).abs() <= 16, "and where the guest has it");
    // The ball is the host's, seen from the other end; the scores are swapped.
    let mut frames = 0;
    for _ in 0..400 {
        p.run(25);
        if get(&p.a, "state") != ":playing" {
            break;
        }
        // Thousandths on the link, not pixels (CADR-0210): within a pixel (16 subpixels).
        if (0..=16 * 126).contains(&int(&p.a, "bx")) {
            assert!((int(&p.a, "bx") + int(&p.b, "bx") - 16 * 126).abs() <= 16, "the ball, mirrored");
            assert!((int(&p.a, "by") - int(&p.b, "by")).abs() <= 16);
        }
        assert_eq!((int(&p.a, "you"), int(&p.a, "cpu")), (int(&p.b, "cpu"), int(&p.b, "you")));
        assert!((int(&p.a, "py") - int(&p.b, "cy")).abs() <= 16, "the host's paddle on the guest");
        frames += 1;
    }
    assert!(frames >= 40, "they played: {frames} frames");
    // The guest's = pauses the host's match too.
    if get(&p.a, "state") == ":playing" {
        p.key(true, Input::Key(Key::Eq));
        p.run(100);
        assert_eq!((get(&p.a, "state"), get(&p.b, "state")), (":paused".into(), ":paused".into()));
    }
    // The link goes down: the match ends on both, and the next one is against the device.
    p.a.set_link(None);
    p.settle();
    p.run(100);
    assert_eq!(get(&p.b, "state"), ":dead");
    assert!(get(&p.b, "message").contains("LINK LOST"), "{}", get(&p.b, "message"));
    assert_eq!(get(&p.b, "link"), "nil");
}

#[test]
fn flameball_over_the_link_both_swing_and_see_one_match() {
    let mut p = Pair::new(flameball(), flameball());
    assert_eq!((get(&p.a, "link"), get(&p.b, "link")), (":host".into(), ":guest".into()));
    // The guest's swing out of play starts the match on the host.
    p.key(true, Input::Key(Key::Digit(5)));
    p.run(100);
    assert_eq!((get(&p.a, "state"), get(&p.b, "state")), (":playing".into(), ":playing".into()));
    let mut rally = 0;
    for _ in 0..2000 {
        p.run(25);
        if get(&p.a, "state") != ":playing" {
            break;
        }
        // Each swings when the ball reaches them; the guest stops returning after a rally of 6.
        let swing_a = get(&p.a, "phase") == ":fly" && get(&p.a, "from") == ":cpu" && int(&p.a, "p") >= 900;
        let swing_b = get(&p.b, "phase") == ":fly" && get(&p.b, "from") == ":cpu" && int(&p.b, "p") >= 860
            && int(&p.a, "rally") < 6;
        if swing_a {
            p.key(false, Input::Key(Key::Digit(5)));
        }
        if swing_b {
            p.key(true, Input::Key(Key::Digit(5)));
        }
        rally = rally.max(int(&p.a, "rally"));
        assert_eq!((int(&p.a, "you"), int(&p.a, "cpu")), (int(&p.b, "cpu"), int(&p.b, "you")), "the hearts");
    }
    assert!(rally >= 3, "they rallied: {rally}");
    p.run(200);
    assert_eq!((get(&p.a, "state"), get(&p.b, "state")), (":dead".into(), ":dead".into()));
    assert!(get(&p.a, "message").contains("YOU WIN"), "{}", get(&p.a, "message"));
    assert!(get(&p.b, "message").contains("THEY WIN"), "{}", get(&p.b, "message"));
}
