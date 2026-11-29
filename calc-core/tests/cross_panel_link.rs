//! CADR-0210: the case-study FSTN unit (128 x 64) and the Sharp unit (200 x 120) play one match
//! over the link, for every two-player game, with each unit as the host in turn. A link carries no
//! pixels: Paddle sends thousandths of its court, Flameball progress in thousandths, Rock Paper
//! Scissors only turns and throws (`docs/design/fstn-case-study.md` §5).
use calc_core::MemoryServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::keys::{Input, Key};
use calc_core::link::Link;
use calc_core::value::Value;
use std::borrow::Cow;
use std::rc::Rc;

/// The case-study FSTN and the Sharp (`hw/screen/panel.json`).
const FSTN: (i32, i32) = (128, 64);
const SHARP: (i32, i32) = (200, 120);

fn launch(id: &'static str, name: &'static str, var: &'static str, src: &'static str, screen: (i32, i32)) -> ClojureApp {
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
        screen,
        check_manifest: true,
    }))
}

fn paddle(screen: (i32, i32)) -> ClojureApp {
    launch("plisp/paddle", "Paddle", "plisp.paddle/paddle", include_str!("../../apps/paddle/src/plisp/paddle.clj"), screen)
}

fn flameball(screen: (i32, i32)) -> ClojureApp {
    let src = include_str!("../../apps/flameball/src/plisp/flameball.clj");
    launch("plisp/flameball", "Flameball", "plisp.flameball/flameball", src, screen)
}

fn rps(screen: (i32, i32)) -> ClojureApp {
    let src = include_str!("../../apps/rps-mini/src/plisp/rps_mini.clj");
    launch("plisp/rps", "Rock Paper Scissors", "plisp.rps-mini/rps", src, screen)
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

/// `a` opens the link (the host), `b` follows (the guest).
struct Pair {
    a: ClojureApp,
    b: ClojureApp,
    svc: MemoryServices,
    la: Link,
    lb: Link,
}

impl Pair {
    fn new(mut a: ClojureApp, mut b: ClojureApp) -> Pair {
        let mut svc = MemoryServices::default();
        svc.tick(1000);
        let (la, lb) = Link::pair();
        a.on_resume(&mut svc);
        b.on_resume(&mut svc);
        a.on_key(Input::Key(Key::Eq), &mut svc);
        b.on_key(Input::Key(Key::Eq), &mut svc);
        a.set_link(Some(la.clone()));
        b.set_link(Some(lb.clone()));
        let mut p = Pair { a, b, svc, la, lb };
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

/// The court's width and height as the app sees it.
fn court(a: &ClojureApp) -> (i64, i64) {
    (int(a, "arena.w"), int(a, "arena.h"))
}

/// Within one pixel (16 subpixels) of the same fraction of the court, across two courts.
fn same_place(x: i64, span_x: i64, y: i64, span_y: i64) -> bool {
    (x * span_y - y * span_x).abs() <= 16 * span_x.max(span_y)
}

fn paddle_across(host: (i32, i32), guest: (i32, i32)) {
    let mut p = Pair::new(paddle(host), paddle(guest));
    assert_eq!(court(&p.a), (host.0 as i64, host.1 as i64), "each draws its own court");
    assert_eq!(court(&p.b), (guest.0 as i64, guest.1 as i64));
    assert_eq!((get(&p.a, "link"), get(&p.b, "link")), (":host".into(), ":guest".into()));
    // The guest's = starts the match on both, though the screens differ.
    p.key(true, Input::Key(Key::Eq));
    p.run(100);
    assert_eq!((get(&p.a, "state"), get(&p.b, "state")), (":playing".into(), ":playing".into()));
    // The guest's paddle goes up, and the host's right paddle with it, by the same fraction.
    let mid = int(&p.b, "py");
    p.key(true, Input::Key(Key::Digit(8)));
    p.run(200);
    p.key(true, Input::KeyUp(Key::Digit(8)));
    p.run(200);
    assert!(int(&p.b, "py") < mid, "the guest's paddle went up");
    let span = |a: &ClojureApp| 16 * (int(a, "arena.h") - int(a, "ph"));
    let ball = |a: &ClojureApp| (16 * (int(a, "arena.w") - 2), 16 * (int(a, "arena.h") - 2));
    let (sa, sb) = (span(&p.a), span(&p.b));
    assert!(same_place(int(&p.a, "cy"), sa, int(&p.b, "py"), sb), "the guest's paddle on the host");
    let mut frames = 0;
    for _ in 0..400 {
        p.run(25);
        if get(&p.a, "state") != ":playing" {
            break;
        }
        let ((ax, ay), (bx, by)) = (ball(&p.a), ball(&p.b));
        if !(0..=ax).contains(&int(&p.a, "bx")) {
            continue; // past the edge, a point being scored: it goes as the edge
        }
        // The ball is the host's, mirrored, as the same fraction of each court.
        assert!(same_place(int(&p.a, "bx"), ax, bx - int(&p.b, "bx"), bx), "the ball across: {} of {ax}, {} of {bx}", int(&p.a, "bx"), int(&p.b, "bx"));
        assert!(same_place(int(&p.a, "by"), ay, int(&p.b, "by"), by), "the ball down");
        assert!(same_place(int(&p.a, "py"), sa, int(&p.b, "cy"), sb), "the host's paddle on the guest");
        assert_eq!((int(&p.a, "you"), int(&p.a, "cpu")), (int(&p.b, "cpu"), int(&p.b, "you")), "the score");
        frames += 1;
    }
    assert!(frames >= 40, "they played: {frames} frames");
}

#[test]
fn paddle_fstn_hosts_a_sharp() {
    paddle_across(FSTN, SHARP);
}

#[test]
fn paddle_sharp_hosts_an_fstn() {
    paddle_across(SHARP, FSTN);
}

fn flameball_across(host: (i32, i32), guest: (i32, i32)) {
    let mut p = Pair::new(flameball(host), flameball(guest));
    assert_eq!((get(&p.a, "link"), get(&p.b, "link")), (":host".into(), ":guest".into()));
    p.key(true, Input::Key(Key::Digit(5)));
    p.run(100);
    assert_eq!((get(&p.a, "state"), get(&p.b, "state")), (":playing".into(), ":playing".into()));
    let mut rally = 0;
    for _ in 0..2000 {
        p.run(25);
        if get(&p.a, "state") != ":playing" {
            break;
        }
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

#[test]
fn flameball_fstn_hosts_a_sharp() {
    flameball_across(FSTN, SHARP);
}

#[test]
fn flameball_sharp_hosts_an_fstn() {
    flameball_across(SHARP, FSTN);
}

fn rps_across(host: (i32, i32), guest: (i32, i32)) {
    let mut p = Pair::new(rps(host), rps(guest));
    // Each picks a hand, then throws: rock on the host, scissors on the guest.
    for guest in [false, true] {
        p.key(guest, Input::Key(Key::Eq));
    }
    p.run(200);
    assert_eq!((get(&p.a, "state"), get(&p.b, "state")), (":choose".into(), ":choose".into()));
    p.key(false, Input::Key(Key::Digit(1)));
    p.run(100);
    p.key(true, Input::Key(Key::Digit(3)));
    p.run(3000);
    assert_eq!((get(&p.a, "state"), get(&p.b, "state")), (":reveal".into(), ":reveal".into()));
    assert_eq!((int(&p.a, "you"), int(&p.a, "calc")), (1, 0), "rock beats scissors on the host");
    assert_eq!((int(&p.b, "you"), int(&p.b, "calc")), (0, 1), "and the guest sees the same round");
}

#[test]
fn rps_fstn_hosts_a_sharp() {
    rps_across(FSTN, SHARP);
}

#[test]
fn rps_sharp_hosts_an_fstn() {
    rps_across(SHARP, FSTN);
}
