//! Two linked calculators: each test holds two matches of one game, hands what one would send to
//! the other (Rock Paper Scissors: through a real `Link` pair), and checks that
//! both screens tell the same match from their own side (docs/design/two-player-games.md).
use calc_core::MemoryServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::keys::{Input, Key};
use calc_core::link::Link;
use calc_core::value::Value;
use std::borrow::Cow;
use std::rc::Rc;

/// A launched game with `extra` evaluated after its source. Macros are expanded as the package
/// build does it.
fn launch(id: &'static str, name: &'static str, var: &'static str, src: &'static str, extra: &str) -> ClojureApp {
    let src = if calc_core::expand::mentions_macros(src) {
        Cow::Owned(calc_core::expand::expand_source(src).expect(id))
    } else {
        Cow::Borrowed(src)
    };
    let files: Vec<Cow<'static, str>> = vec![src, Cow::Owned(extra.to_string())];
    let mut app = ClojureApp::installed(Rc::new(AppSource {
        id: AppId::from_static(id),
        name: Cow::Borrowed(name),
        files: files.into(),
        app_var: Cow::Borrowed(var),
        screen: (128, 64),
        check_manifest: true,
    }));
    app.on_resume(&mut MemoryServices::default());
    assert!(!app.failed(), "{}", app.error_text());
    app
}

fn call(app: &ClojureApp, f: &str, args: Vec<Value>) -> Value {
    app.call_var(f, args).unwrap_or_else(|e| panic!("{f}: {e:?}"))
}

fn get(m: &Value, k: &str) -> Value {
    ClojureApp::get(m, k).unwrap_or_else(|| panic!("no {k}"))
}

fn int(m: &Value, k: &str) -> i64 {
    match get(m, k) {
        Value::Int(n) => n,
        other => panic!("{k}: {other:?}"),
    }
}

fn kw(m: &Value, k: &str) -> String {
    match ClojureApp::get(m, k) {
        Some(Value::Keyword(s)) => s.to_string(),
        _ => String::new(),
    }
}

/// The first line of the end message.
fn message(m: &Value) -> String {
    format!("{:?}", get(m, "message"))
}

// A pair is {:a host :b guest}. `seat` is the one input both calculators act on.
const PADDLE: &str = "(ns plisp.paddle)
(defn fresh [seed]
  {:a (new-game {:screen {:w 128 :h 64} :seed seed :best 0 :link :host})
   :b (new-game {:screen {:w 128 :h 64} :seed seed :best 0 :link :guest})})
(defn bot [m]
  (let [c (+ (:py m) (* 8 (:ph m))) d (- (:by m) c)]
    (cond (> d 60) :wheel-down (< d -60) :wheel-up :else :middle)))
(defn step2 [p host-plays guest-plays]
  (let [a (:a p) b (:b p)
        in-a (if host-plays (bot a) :middle)
        in-b (if guest-plays (bot b) :middle)
        b (steer b in-b)
        a (tick (play (steer a in-a) :cpu in-b))
        b (tick b)]
    {:a a :b (follow b (snapshot a))}))
(defn refused [m] (= m (follow m [1 2]) (follow m [128 32 0 0 0 0 0 0 0 0]) (follow m :x)
                     (follow m [0 0 0 0 0 0 0 nil]) (follow m [0 0 0 0 0 0 0 12])
                     (follow m [1001 0 0 0 0 0 0 0]) (follow m [0 0 0 0 -1 0 0 0])))";

fn paddle(extra: &str) -> ClojureApp {
    let src = include_str!("../../apps/paddle/src/plisp/paddle.clj");
    launch("plisp/paddle", "Paddle", "plisp.paddle/paddle", src, extra)
}

#[test]
fn paddle_two_calculators_show_one_match_from_both_ends() {
    let app = paddle(PADDLE);
    for (host_plays, guest_plays) in [(true, false), (false, true), (true, true)] {
        let mut p = call(&app, "plisp.paddle/fresh", vec![Value::Int(7)]);
        assert!(matches!(call(&app, "plisp.paddle/refused", vec![get(&p, "b")]), Value::Bool(true)));
        let mut ended = false;
        for _ in 0..4000 {
            p = call(&app, "plisp.paddle/step2", vec![p, Value::Bool(host_plays), Value::Bool(guest_plays)]);
            let (a, b) = (get(&p, "a"), get(&p, "b"));
            // The link carries thousandths, not pixels (CADR-0210): within a pixel (16 subpixels).
            let near = |x: i64, y: i64| (x - y).abs() <= 16;
            // A ball past the edge (a point being scored) goes as the edge.
            if (0..=16 * 126).contains(&int(&a, "bx")) {
                assert!(near(int(&a, "bx") + int(&b, "bx"), 16 * 126), "the ball, mirrored");
                assert!(near(int(&a, "by"), int(&b, "by")));
            }
            assert!(near(int(&a, "py"), int(&b, "cy")) && near(int(&a, "cy"), int(&b, "py")), "the paddles");
            assert_eq!((int(&a, "you"), int(&a, "cpu")), (int(&b, "cpu"), int(&b, "you")), "the score");
            assert_eq!(kw(&a, "state"), kw(&b, "state"));
            if kw(&a, "state") == "dead" {
                let (won, lost) = if int(&a, "you") == 7 { (a, b) } else { (b, a) };
                assert!(message(&won).contains("YOU WIN"), "{}", message(&won));
                assert!(message(&lost).contains("THEY WIN"), "{}", message(&lost));
                ended = true;
                break;
            }
        }
        if host_plays != guest_plays {
            assert!(ended, "a player who never moves loses");
            let a = get(&p, "a");
            assert_eq!(int(&a, "you") == 7, host_plays, "the one who plays wins");
        }
    }
}

const FLAMEBALL: &str = "(ns plisp.flameball)
(defn fresh []
  {:a (new-match {:screen {:w 128 :h 64} :seed 1 :best 0 :link :host})
   :b (new-match {:screen {:w 128 :h 64} :seed 1 :best 0 :link :guest})})
(defn bot [m most]
  (if (and (= :fly (:phase m)) (= :cpu (:from m)) (>= (:p m) 900) (< (:rally m) most)) :swing :none))
(defn step2 [p host-most guest-most]
  (let [a (:a p) b (:b p)
        in-b (bot b guest-most)
        a (play (swing a (bot a host-most)) :cpu in-b)
        a (tick a)]
    {:a a :b (follow (tick (swing b in-b)) (snapshot a))}))
(defn whiff-costs [p]
  (let [a (:a p)
        a1 (play (assoc a :phase :fly :from :you :p 500) :cpu :swing)
        a2 (play (assoc a1 :p 900) :cpu :swing)]
    (= [6 0] [(:cpu-cool a1) (:rally a2)])))
(defn own-ball [p]
  (let [a (assoc (:a p) :phase :fly :from :cpu :p 900)] (= 0 (:rally (play a :cpu :swing)))))
(defn refused [m] (= m (follow m [1 2]) (follow m [9 0 0 0 0 3 3 0 0]) (follow m :x)))";

#[test]
fn flameball_two_calculators_show_one_match_from_both_ends() {
    let src = include_str!("../../apps/flameball/src/plisp/flameball.clj");
    let app = launch("plisp/flameball", "Flameball", "plisp.flameball/flameball", src, FLAMEBALL);
    for (host_most, guest_most) in [(99, 4), (3, 99)] {
        let mut p = call(&app, "plisp.flameball/fresh", vec![]);
        for f in ["whiff-costs", "own-ball"] {
            let f = format!("plisp.flameball/{f}");
            assert!(matches!(call(&app, &f, vec![p.clone()]), Value::Bool(true)), "{f}");
        }
        assert!(matches!(call(&app, "plisp.flameball/refused", vec![get(&p, "b")]), Value::Bool(true)));
        let mut best = 0;
        for _ in 0..3000 {
            p = call(&app, "plisp.flameball/step2", vec![p, Value::Int(host_most), Value::Int(guest_most)]);
            let (a, b) = (get(&p, "a"), get(&p, "b"));
            assert_eq!((int(&a, "you"), int(&a, "cpu")), (int(&b, "cpu"), int(&b, "you")), "the hearts");
            assert_eq!((int(&a, "p"), int(&a, "rally")), (int(&b, "p"), int(&b, "rally")));
            assert_eq!(kw(&a, "phase"), kw(&b, "phase"));
            assert_ne!(kw(&a, "from"), kw(&b, "from"), "each sees itself on the left");
            assert_eq!(int(&a, "you-pose"), int(&b, "cpu-pose"));
            best = best.max(int(&a, "rally"));
            if kw(&a, "state") == "dead" {
                break;
            }
        }
        let (a, b) = (get(&p, "a"), get(&p, "b"));
        assert_eq!((kw(&a, "state"), kw(&b, "state")), ("dead".into(), "dead".into()));
        assert!(best >= 3, "they rallied: {best}");
        let (won, lost) = if host_most == 99 { (a, b) } else { (b, a) };
        assert!(message(&won).contains("YOU WIN"), "{}", message(&won));
        assert!(message(&lost).contains("THEY WIN"), "{}", message(&lost));
    }
}

const RPS: &str = "(ns plisp.rps-mini)
(defn hidden? [m] ; the screens do not depend on the linked player's throw before the reveal
  (let [n (assoc m :theirs nil)]
    (= [(draw m {:w 128 :h 64}) (draw m {:w 128 :h 32})] [(draw n {:w 128 :h 64}) (draw n {:w 128 :h 32})])))
(defn refused? [m] ; a message that is not their next throw, with a hand, changes nothing
  (= m (receive m nil 1) (receive m [7 :rock :dark] 1) (receive m [1 :well :dark] 1) (receive m [1 :rock :blue] 1)
     (receive m [1 :rock] 1) (receive m :x 1) (receive m [:a :rock :dark] 1)))
(defn refused-send [m] (first (step m [:link/refused [1 :rock :dark] :down] {:now (:now m)})))
(defn unlinked? [m] (let [d (assoc m :link false)] (= d (receive d [1 :rock :dark] 1))))";

fn rps() -> ClojureApp {
    launch("plisp/rps", "Rock Paper Scissors", "plisp.rps-mini/rps", include_str!("../../apps/rps-mini/src/plisp/rps_mini.clj"), RPS)
}

fn tap(a: &mut ClojureApp, k: Key, svc: &mut MemoryServices) {
    a.on_key(Input::KeyDown(k), svc);
    a.on_key(Input::KeyUp(k), svc);
}

/// Carries the link both ways and lets `ms` pass.
fn pass(a: &mut ClojureApp, b: &mut ClojureApp, la: &Link, lb: &Link, svc: &mut MemoryServices, ms: u64) {
    for _ in 0..(ms / 50).max(4) {
        Link::carry(la, lb);
        svc.tick(50);
        a.tick(svc);
        b.tick(svc);
    }
    assert!(!a.failed() && !b.failed(), "{}{}", a.error_text(), b.error_text());
}

/// Picks `hand` on the hand picker, wherever it is shown.
fn pick(a: &mut ClojureApp, hand: &str, svc: &mut MemoryServices) {
    let order = format!("{:?}", get(a.model().unwrap(), "order"));
    let first = order.find(hand) < order.find(if hand == "dark" { "light" } else { "dark" });
    tap(a, Key::Digit(if first { 1 } else { 2 }), svc);
    assert_eq!(kw(a.model().unwrap(), "hand"), hand);
}

#[test]
fn rps_two_calculators_hide_both_throws_and_agree() {
    let mut svc = MemoryServices::default();
    svc.tick(5000);
    let (mut a, mut b) = (rps(), rps());
    let (la, lb) = Link::pair();
    for x in [&mut a, &mut b] {
        tap(x, Key::Eq, &mut svc); // closes the instructions
    }
    a.set_link(Some(la.clone()));
    b.set_link(Some(lb.clone()));
    pass(&mut a, &mut b, &la, &lb, &mut svc, 200);
    let m = |x: &ClojureApp| x.model().unwrap().clone();
    assert_eq!(kw(&m(&a), "state"), "hand", "the link waits for the hand pick");
    // Each player's own hand goes across: A dark, B light.
    pick(&mut a, "dark", &mut svc);
    pick(&mut b, "light", &mut svc);
    let state = |x: &ClojureApp| kw(&m(x), "state");
    let score = |x: &ClojureApp| (int(&m(x), "you"), int(&m(x), "calc"));
    assert!(matches!(call(&b, "plisp.rps-mini/refused?", vec![m(&b)]), Value::Bool(true)));
    assert!(matches!(call(&b, "plisp.rps-mini/unlinked?", vec![m(&b)]), Value::Bool(true)), "a calculator with no link ignores throws");
    // A throws first; B does not see it.
    tap(&mut a, Key::Digit(1), &mut svc);
    pass(&mut a, &mut b, &la, &lb, &mut svc, 200);
    assert_eq!((state(&a), state(&b)), ("wait".into(), "choose".into()));
    assert!(matches!(call(&b, "plisp.rps-mini/hidden?", vec![m(&b)]), Value::Bool(true)));
    tap(&mut b, Key::Digit(3), &mut svc);
    pass(&mut a, &mut b, &la, &lb, &mut svc, 200);
    assert_eq!((state(&a), state(&b)), ("reveal".into(), "reveal".into()));
    assert_eq!((score(&a), score(&b)), ((1, 0), (0, 1)), "rock beat scissors");
    assert_eq!((kw(&m(&a), "their-hand"), kw(&m(&b), "their-hand")), ("light".into(), "dark".into()));
    // A moves on and throws while B still shows the round: B gets it for its next throw. A draw
    // is thrown again.
    for (ta, tb, after) in [(2, 2, (1, 0)), (2, 1, (2, 0)), (1, 2, (2, 1)), (3, 2, (3, 1))] {
        pass(&mut a, &mut b, &la, &lb, &mut svc, 4000);
        tap(&mut a, Key::Eq, &mut svc);
        tap(&mut a, Key::Digit(ta), &mut svc);
        pass(&mut a, &mut b, &la, &lb, &mut svc, 200);
        assert_eq!(state(&b), "reveal");
        tap(&mut b, Key::Eq, &mut svc);
        assert!(matches!(call(&b, "plisp.rps-mini/hidden?", vec![m(&b)]), Value::Bool(true)));
        tap(&mut b, Key::Digit(tb), &mut svc);
        pass(&mut a, &mut b, &la, &lb, &mut svc, 200);
        assert_eq!(score(&a), after);
        assert_eq!(score(&b), (after.1, after.0));
    }
    // The match is over on both, and a rematch keeps the throws in step.
    pass(&mut a, &mut b, &la, &lb, &mut svc, 4000);
    tap(&mut a, Key::Eq, &mut svc);
    tap(&mut b, Key::Eq, &mut svc);
    assert_eq!((state(&a), state(&b)), ("over".into(), "over".into()));
    let screen = |x: &ClojureApp| format!("{:?}", call(x, "plisp.rps-mini/draw", vec![m(x), Value::map(vec![(Value::keyword("w"), Value::Int(128)), (Value::keyword("h"), Value::Int(32))]).unwrap()]));
    assert!(screen(&a).contains("YOU WIN") && screen(&b).contains("THEY WIN"));
    tap(&mut a, Key::Eq, &mut svc);
    tap(&mut a, Key::Digit(1), &mut svc);
    pass(&mut a, &mut b, &la, &lb, &mut svc, 200);
    tap(&mut b, Key::Eq, &mut svc);
    tap(&mut b, Key::Digit(2), &mut svc);
    pass(&mut a, &mut b, &la, &lb, &mut svc, 200);
    assert_eq!((score(&a), score(&b)), ((0, 1), (1, 0)));
    // When A leaves, B goes back to the calculator, with a new match.
    a.set_link(None);
    pass(&mut a, &mut b, &la, &lb, &mut svc, 200);
    assert_eq!((format!("{:?}", get(&m(&b), "link")), score(&b)), ("Bool(false)".into(), (0, 0)));
    // A was not told the link went; its next send is refused, and it goes back to the calculator.
    let back = call(&a, "plisp.rps-mini/refused-send", vec![m(&a)]);
    assert_eq!((format!("{:?}", get(&back, "link")), kw(&back, "state")), ("Bool(false)".into(), "choose".into()));
}

// Two players on one calculator, a wheel each (CADR-0106 decision 10). The events are the app's
// own: these call its update function, so they do not need a host that sends the side.
const WHEELS: &str = "(ns plisp.paddle)
(def cx {:now 1000 :screen {:w 128 :h 64}})
(defn go [m evs] (reduce (fn [m ev] (first (update-fn m ev cx))) m evs))
(defn title [] (first (init cx)))
(defn ys [m] [(:py m) (:cy m)])
(defn at [evs] (ys (go (title) evs)))
(def two [[:wheel/turn -1 :left] [:wheel/click :right]])
(def one [[:wheel/click :left] [:wheel/click :left]])
(defn check []
  (let [t (title) mid (first (ys t)) step tap-step
        still [mid mid]]
    [(= [1 nil :ready] [(:players t) (:link t) (:state t)])
     ;; either wheel chooses on the title, and choosing does not start
     (= [2 :wheels :ready] (let [m (go t [[:wheel/turn -1 :right]])] [(:players m) (:link m) (:state m)]))
     (= [1 nil :ready] (let [m (go t [[:wheel/turn -2 :left] [:wheel/turn 1 :right]])] [(:players m) (:link m) (:state m)]))
     ;; the click or = that closes the instructions does not start; the next one does
     (every? (fn [ev] (= :ready (:state (go t [ev]))))
             [[:wheel/click :left] [:wheel/click :right] [:wheel/click] [:key :k/eq]])
     (= [1 :playing] (let [m (go t one)] [(:players m) (:state m)]))
     ;; a click of either wheel, one with no side, and = start it
     (every? (fn [ev] (= [2 :playing] (let [m (go t [[:wheel/turn -1] ev])] [(:players m) (:state m)])))
             [[:wheel/click :left] [:wheel/click :right] [:wheel/click] [:key :k/eq]])
     ;; two players: each wheel its own paddle, up is up on both, no side moves both
     (= [(- mid step) mid] (at (conj two [:wheel/turn 1 :left])))
     (= [mid (- mid step)] (at (conj two [:wheel/turn 1 :right])))
     (= [(+ mid step) (- mid step)] (at (conj two [:wheel/turn -1 :left] [:wheel/turn 1 :right])))
     (= [(- mid step) (- mid step)] (at (conj two [:wheel/turn 1])))
     ;; no key moves a paddle
     (= still (at (conj two [:key :k/d8] [:key/up :k/d8] [:key :k/d2])))
     ;; = and either click pause and resume
     (= :paused (:state (go t (conj two [:key :k/eq]))))
     (= :playing (:state (go t (conj two [:key :k/eq] [:wheel/click :left]))))
     ;; one player: either wheel moves yours only
     (every? (fn [ev] (= [(- mid step) mid] (at (conj one ev))))
             [[:wheel/turn 1 :left] [:wheel/turn 1 :right] [:wheel/turn 1]])
     ;; the device does not move the right paddle of two players
     (= mid (:cy (tick (assoc (go t two) :wait 0 :vx 20 :aim 0))))
     ;; the winner is named by side, a turn leaves the winner on screen, a
     ;; press goes to the title with the same choice
     (= \"LEFT WINS\" (first (:message (point (assoc (go t two) :you 6) :you))))
     (= \"RIGHT WINS\" (first (:message (point (assoc (go t two) :cpu 6) :cpu))))
     (= \"DEVICE WINS\" (first (:message (point (assoc (go t one) :cpu 6) :cpu))))
     (= [:dead 7] (let [m (go (assoc (go t two) :state :dead :g/flash 0 :you 7) [[:wheel/turn 1 :right]])]
                    [(:state m) (:you m)]))
     (= [2 :wheels :ready 0]
        (let [m (go (assoc (go t two) :state :dead :g/flash 0 :you 7) [[:wheel/click :left]])]
          [(:players m) (:link m) (:state m) (:you m)]))]))
(defn titles [] (str (draw (title) {:w 128 :h 64}) (draw (go (title) [[:wheel/turn -1 :left]]) {:w 128 :h 32})))";

#[test]
fn paddle_two_players_on_one_calculator_have_a_wheel_each() {
    let app = paddle(WHEELS);
    let got = format!("{:?}", call(&app, "plisp.paddle/check", vec![]));
    assert!(got.contains("true") && !got.contains("false"), "{got}");
    let titles = format!("{:?}", call(&app, "plisp.paddle/titles", vec![]));
    assert!(titles.contains("TURN: PLAYERS 1") && titles.contains("TURN: PLAYERS 2") && !titles.contains(":tiny"), "{titles}");
}
