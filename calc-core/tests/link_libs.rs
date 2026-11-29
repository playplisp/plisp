//! CADR-0183: `plisp.turns` and `plisp.live`, played by two apps through `calc_core::link`.

use std::borrow::Cow;
use std::rc::Rc;

use calc_core::MemoryServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::keys::{Input, Key};
use calc_core::link::Link;

fn app(text: String) -> ClojureApp {
    ClojureApp::installed(Rc::new(AppSource {
        id: AppId::from_static("user/t"),
        name: Cow::Borrowed("T"),
        files: vec![Cow::Owned(text)].into(),
        app_var: Cow::Borrowed("t/app"),
        screen: (128, 64),
        check_manifest: true,
    }))
}

const MANIFEST: &str = "(defn view [m screen] [])
  (defapp app {:id :user/t :name \"T\" :uses #{:link} :input #{:raw}}
    :init init :update upd :view view)";

/// A board of numbers 1 to 9, each taken once; `+` moves a cursor, at any time.
fn turns_app(first: &str) -> ClojureApp {
    app(format!(
        "(ns t (:require [plisp.turns :as t]))
         (defn take-n [m side n]
           (when (and (<= 1 n 9) (not (some (fn [x] (= n (second x))) (:board m))))
             (update m :board conj [side n])))
         (def opts {{:apply (fn [m side mv]
                              (if (= side :both) (assoc m :scored mv) (take-n m side mv)))}})
         (defn init [cx] [(t/start {{:board [] :cursor 0}} {{:first {first}}}) []])
         (def digits {{:k/d1 1 :k/d2 2 :k/d3 3 :k/d4 4 :k/d5 5 :k/d6 6 :k/d7 7 :k/d8 8 :k/d9 9}})
         (defn upd [m e cx]
           (or (t/handle m e opts)
               (cond
                 (= e [:key :k/add]) [(update m :cursor inc) []]
                 (= e [:key :k/c]) [(t/cancel m) []]
                 (and (= (first e) :key) (get digits (second e))) (t/move m (get digits (second e)) opts)
                 :else [m []])))
         {MANIFEST}"
    ))
}

fn get(a: &ClojureApp, path: &str) -> String {
    assert_eq!(a.error_text(), "");
    let mut v = a.model().unwrap().clone();
    for k in path.split('.') {
        v = ClojureApp::get(&v, k).unwrap_or(calc_core::value::Value::Nil);
    }
    calc_core::printer::print(&v)
}

fn key(a: &mut ClojureApp, k: Key, svc: &mut MemoryServices) {
    a.on_key(Input::Key(k), svc);
}

fn settle(a: &mut ClojureApp, b: &mut ClojureApp, la: &Link, lb: &Link, svc: &mut MemoryServices) {
    for _ in 0..4 {
        Link::carry(la, lb);
        a.tick(svc);
        b.tick(svc);
    }
}

fn pair(
    mut a: ClojureApp,
    mut b: ClojureApp,
    svc: &mut MemoryServices,
) -> (ClojureApp, ClojureApp, Link, Link) {
    let (la, lb) = Link::pair();
    a.on_resume(svc);
    b.on_resume(svc);
    a.set_link(Some(la.clone()));
    b.set_link(Some(lb.clone()));
    settle(&mut a, &mut b, &la, &lb, svc);
    (a, b, la, lb)
}

#[test]
fn turns_alternate_and_a_premove_plays_itself() {
    let mut svc = MemoryServices::default();
    let (mut a, mut b, la, lb) = pair(turns_app(":a"), turns_app(":a"), &mut svc);
    assert_eq!(get(&a, "turns.side"), ":a");
    assert_eq!(get(&b, "turns.status"), ":playing");
    // B is waiting, but nothing locks: its cursor moves, and its 5 is a pre-move.
    key(&mut b, Key::Add, &mut svc);
    key(&mut b, Key::Digit(5), &mut svc);
    assert_eq!(get(&b, "cursor"), "1");
    assert_eq!(get(&b, "turns.premove"), "5");
    key(&mut a, Key::Digit(3), &mut svc);
    settle(&mut a, &mut b, &la, &lb, &mut svc);
    // A's 3 landed; B's pre-move 5 played itself and reached A.
    assert_eq!(get(&a, "board"), "[[:a 3] [:b 5]]");
    assert_eq!(get(&b, "board"), "[[:a 3] [:b 5]]");
    assert_eq!(get(&a, "turns.n"), "2");
    // A pre-move that is illegal when its turn comes is dropped, and the game is told.
    key(&mut b, Key::Digit(7), &mut svc);
    key(&mut a, Key::Digit(7), &mut svc);
    settle(&mut a, &mut b, &la, &lb, &mut svc);
    assert_eq!(get(&b, "turns.dropped"), "true");
    assert_eq!(get(&b, "turns.premove"), "nil");
    assert_eq!(get(&b, "board"), "[[:a 3] [:b 5] [:a 7]]");
    // An illegal move on one's turn is not sent.
    key(&mut b, Key::Digit(3), &mut svc);
    settle(&mut a, &mut b, &la, &lb, &mut svc);
    assert_eq!(get(&a, "board"), "[[:a 3] [:b 5] [:a 7]]");
    key(&mut b, Key::Digit(9), &mut svc);
    settle(&mut a, &mut b, &la, &lb, &mut svc);
    assert_eq!(get(&a, "board"), get(&b, "board"));
    assert_eq!(get(&a, "turns.status"), ":playing");
}

#[test]
fn together_both_move_and_neither_sees_first() {
    let mut svc = MemoryServices::default();
    let (mut a, mut b, la, lb) = pair(turns_app(":together"), turns_app(":together"), &mut svc);
    key(&mut a, Key::Digit(1), &mut svc);
    settle(&mut a, &mut b, &la, &lb, &mut svc);
    assert_eq!(get(&a, "scored"), "nil");
    assert_eq!(get(&b, "scored"), "nil", "B has A's throw, but no pair yet");
    key(&mut b, Key::Digit(2), &mut svc);
    settle(&mut a, &mut b, &la, &lb, &mut svc);
    assert_eq!(get(&a, "scored"), "[1 2]");
    assert_eq!(get(&b, "scored"), "[2 1]");
    // The next turn.
    key(&mut b, Key::Digit(3), &mut svc);
    key(&mut a, Key::Digit(4), &mut svc);
    settle(&mut a, &mut b, &la, &lb, &mut svc);
    assert_eq!(get(&a, "scored"), "[4 3]");
    assert_eq!(get(&a, "turns.n"), "1");
}

/// Side :a counts B's inputs and shares its count; B shows the newest count.
fn live_app() -> ClojureApp {
    app(format!(
        "(ns t (:require [plisp.live :as l]))
         (defn opts [cx] {{:on-input (fn [m side in] (update m :got conj in))
                          :on-snapshot (fn [m snap] (assoc m :shown snap))
                          :now (:now cx)}})
         (defn init [cx] [(l/start {{:got [] :shown nil}}) []])
         (defn upd [m e cx]
           (or (l/handle m e (opts cx))
               (cond
                 (= e [:key :k/eq]) (l/share m [(count (:got m))] (:now cx))
                 (= e [:key :k/d8]) (l/input m :up)
                 (= e [:key :k/d9])
                 (reduce (fn [[m fx] i] (let [[m2 fx2] (l/input m i)] [m2 (into fx fx2)]))
                         [m []] (range 20))
                 :else [m []])))
         {MANIFEST}"
    ))
}

#[test]
fn live_inputs_are_never_lost_and_snapshots_follow() {
    let mut svc = MemoryServices::default();
    let (mut a, mut b, la, lb) = pair(live_app(), live_app(), &mut svc);
    assert_eq!(get(&a, "live.side"), ":a");
    key(&mut b, Key::Digit(8), &mut svc);
    settle(&mut a, &mut b, &la, &lb, &mut svc);
    assert_eq!(get(&a, "got"), "[:up]");
    // Twenty in one update: some go, some are refused and wait; all go with B's next shares.
    key(&mut b, Key::Digit(9), &mut svc);
    settle(&mut a, &mut b, &la, &lb, &mut svc);
    assert_ne!(get(&b, "live.pending"), "[]", "some wait for the next call");
    for _ in 0..3 {
        svc.tick(1000);
        key(&mut b, Key::Eq, &mut svc);
        settle(&mut a, &mut b, &la, &lb, &mut svc);
    }
    assert_eq!(get(&b, "live.pending"), "[]");
    let want: Vec<String> = (0..20).map(|i| i.to_string()).collect();
    assert_eq!(get(&a, "got"), format!("[:up {}]", want.join(" ")));
    // The host shares; the guest shows it.
    key(&mut a, Key::Eq, &mut svc);
    settle(&mut a, &mut b, &la, &lb, &mut svc);
    assert_eq!(get(&b, "shown"), "[21]");
    // Too soon after: not sent, and the next carries the news.
    key(&mut a, Key::Eq, &mut svc);
    settle(&mut a, &mut b, &la, &lb, &mut svc);
    assert_eq!(get(&a, "live.tick"), "1");
}
