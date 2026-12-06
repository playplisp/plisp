//! PART1 checkpoint (from tracer TB-21; `docs/design/sim-parts.md` §7.5, §11): the dice app, shaken
//! through the simulated LIS3DH. The host's motion goes in as m/s² (`PartInput::Motion`, as the
//! embed's `sensors` message gives it), the app reads the chip's registers with `[:io/i2c]` at 20
//! frames a second, and close hard samples roll the die.
//!
//! The two shake tests are PART1-BUS's red tests: they pass once `register.rs` models the LIS3DH
//! from `calc-device/parts/lis3dh.edn`. The tracer passed them with a hard-coded chip.

use std::borrow::Cow;
use std::rc::Rc;

use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_device::sim::SharedServices;
use calc_device::sim_parts::PartInput;

const DICE: &str = r#"(ns my.dice
  "Shake to roll. Plug a LIS3DH into a Qwiic port, or open this on a phone."
  (:require [plisp.app :refer [defapp]]))

(def acc 0x18)

(defn init [cx]
  [{:die 1 :hits 0 :rolling 0 :rolls 0 :err nil}
   [[:io/i2c :cfg acc [0x20 0x57] 0] [:io/i2c :cfg acc [0x23 0x88] 0]]])

(defn mg [lo hi]
  (let [v (+ lo (* 256 hi))]
    (quot (if (> v 32767) (- v 65536) v) 16)))

(defn hard? [[xl xh yl yh zl zh]]
  (let [x (mg xl xh) y (mg yl yh) z (mg zl zh)]
    (> (+ (* x x) (* y y) (* z z)) 2250000)))

(defn step [m [tag a b] cx]
  (case tag
    :frame   [m [[:io/i2c :xyz acc [0xA8] 6]]]
    :io/data (if (= a :xyz)
               (let [hits (if (hard? b) (+ 2 (:hits m)) (max 0 (dec (:hits m))))]
                 [(if (>= hits 6)
                    (assoc m :hits 0 :rolling 16 :rolls (inc (:rolls m)) :err nil)
                    (assoc m :hits hits :err nil))
                  []])
               [m []])
    :io/error [(assoc m :err b) []]
    [m []]))

(def pips {1 [4] 2 [0 8] 3 [0 4 8] 4 [0 2 6 8] 5 [0 2 4 6 8] 6 [0 2 3 5 6 8]})

(defn tumble
  "Flip faces every frame, then every 2nd, 3rd, 4th: the die slows to a stop."
  [m cx]
  (let [r (:rolling m)]
    (cond (zero? r) m
          (zero? (rem r (inc (quot (- 16 r) 4)))) (assoc m :rolling (dec r) :die (inc (rand-int 6)))
          :else (assoc m :rolling (dec r)))))

(defn draw [m screen]
  (let [r (:rolling m)
        x (quot (- (:w screen) 40) 2)
        y (- (quot (- (:h screen) 40) 2) (if (pos? r) (* 3 (abs (- 2 (rem r 4)))) 0))]
    (if (:err m)
      [[:clear] [:text (quot (:w screen) 2) (quot (:h screen) 2) "PLUG IN AN ACCELEROMETER" {:align :center}]]
      (into [[:clear] [:rect x y 40 40] [:rect (inc x) (inc y) 38 38]]
            (for [i (pips (:die m))]
              [:fill (+ x 5 (* 12 (rem i 3))) (+ y 5 (* 12 (quot i 3))) 6 6])))))

(defapp dice
  {:id :my/dice :name "Dice" :version 1 :uses #{:io} :parts #{:lis3dh}
   :input #{:raw} :screen :stretch}
  :init   init
  :update (fn [m ev cx] (let [[m fx] (step m ev cx)] [(tumble m cx) fx]))
  :view   draw
  :subs   (fn [m] {:frames 20}))
"#;

fn app() -> ClojureApp {
    ClojureApp::installed(Rc::new(AppSource {
        id: AppId::from_static("my/dice"),
        name: Cow::Borrowed("Dice"),
        files: vec![Cow::Borrowed(DICE)].into(),
        app_var: Cow::Borrowed("my.dice/dice"),
        screen: (160, 120),
        check_manifest: true,
    }))
}

fn get(a: &ClojureApp, k: &str) -> String {
    assert_eq!(a.error_text(), "");
    calc_core::printer::print(&ClojureApp::get(a.model().unwrap(), k).unwrap())
}

/// Run `n` frames, 50 ms apart, with the motion from `mg` (milli-g) for each.
fn frames(a: &mut ClojureApp, svc: &mut SharedServices, n: usize, mg: impl Fn(usize) -> [i16; 3]) {
    for i in 0..n {
        let accel = mg(i).map(|m| m as f32 * 9.80665 / 1000.0);
        svc.part_input(&PartInput::Motion { accel, gyro: None });
        svc.0.borrow_mut().tick(50);
        a.tick(svc);
        a.tick(svc); // the :io/data answer of this frame's read
    }
}

/// A calculator with a LIS3DH on its Qwiic port.
fn plugged() -> SharedServices {
    let svc = SharedServices::default();
    assert_eq!(svc.plug_part("lis3dh", None), Ok(0x18));
    svc
}

#[test]
fn with_nothing_plugged_in_it_asks_for_an_accelerometer() {
    let mut svc = SharedServices::default();
    let mut a = app();
    a.on_resume(&mut svc);
    frames(&mut a, &mut svc, 3, |_| [0, 0, 1000]);
    assert_eq!(get(&a, "err"), ":no-ack");
    assert_eq!(a.parts(), ["lis3dh"]);
}

#[test]
#[ignore = "red until PART1-BUS models the LIS3DH"]
fn resting_never_rolls() {
    let mut svc = plugged();
    let mut a = app();
    a.on_resume(&mut svc);
    frames(&mut a, &mut svc, 40, |_| [0, 0, 1000]);
    assert_eq!(get(&a, "rolls"), "0");
    assert_eq!(get(&a, "err"), "nil");
}

#[test]
#[ignore = "red until PART1-BUS models the LIS3DH"]
fn a_shake_rolls_once_and_settles() {
    let mut svc = plugged();
    let mut a = app();
    a.on_resume(&mut svc);
    frames(&mut a, &mut svc, 10, |_| [0, 0, 1000]);
    // Half a second of shaking: hard swings with a near-zero sample at each turn.
    frames(&mut a, &mut svc, 10, |i| match i % 3 {
        0 => [2000, 0, 1000],
        1 => [0, 0, 100],
        _ => [-2000, 0, 1000],
    });
    frames(&mut a, &mut svc, 30, |_| [0, 0, 1000]);
    let rolls: u32 = get(&a, "rolls").parse().unwrap();
    assert!(rolls >= 1, "rolls {rolls}");
    assert_eq!(get(&a, "rolling"), "0", "the die settles");
    // The view draws the face's pips, and nothing fails while it does.
    let calc_core::view::AppView::Draw(cmds) = a.view() else {
        panic!("not a draw list")
    };
    let fills = cmds
        .iter()
        .filter(|c| matches!(c, calc_core::view::DrawCmd::Fill { .. }))
        .count();
    assert_eq!(fills.to_string(), get(&a, "die"), "one pip a point");
    let die: u32 = get(&a, "die").parse().unwrap();
    assert!((1..=6).contains(&die));
}
