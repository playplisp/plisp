(ns plisp.pet.view-test
  "CRT1-T0 red tests for CRT1-T7: the draw list (apps/pet/CONTRACT.md §5) and the runner's draw
  checks at 128x64 and 128x32."
  (:require [clojure.test :refer [deftest is testing]]
            [plisp.pet.rules :as rules]
            [plisp.pet.view :as view]
            [plisp.runner.checks :as checks]))

(def s64 {:w 128 :h 64 :depth 1 :layout :tiny})
(def s32 {:w 128 :h 32 :depth 1 :layout :tiny})
(def root {:path [] :cursor 0 :screen nil})
(defn- app-model [p & {:as more}]
  (merge {:pet p :menu root :alarm-at nil :badge nil :idle-at nil :anim-until nil :frame 0} more))
(def child (delay (rules/advance (rules/new-egg nil 777 0) 7200000)))

(deftest the-status-bar-and-the-rule
  (let [d (view/draw (app-model @child) s64)]
    (is (= [:clear] (first d)))
    (is (= [[:sprite :pet/heart 0 1] [:sprite :pet/heart 7 1] [:sprite :pet/heart-empty 14 1] [:sprite :pet/heart-empty 21 1]]
           (filterv #(and (= :sprite (first %)) (= 1 (nth % 3)) (< (nth % 2) 32)) d)) "hunger 2")
    (is (some #{[:sprite :pet/heart 39 1]} d) "happy 2")
    (is (some #{[:line 0 9 127 9]} d))))

(deftest the-room-and-the-panel
  (let [d (view/draw (app-model @child) s64)]
    (is (some #{[:line 0 58 71 58]} d) "the floor")
    (is (some #{[:sprite :pet/mote-child-0 28 42]} d) "the pet, centred in the 72 px room")
    (is (some #{[:line 72 10 72 63]} d) "the panel edge")
    (is (some #{[:text 74 11 "Pet" {:font :lcd5x7}]} d))
    (is (some #{[:text 74 20 "Feed" {:font :lcd5x7}]} d))
    (is (some #{[:invert 72 19 56 9]} d) "the selected row")
    (is (some #{[:dither 72 37 56 9 8]} d) "Clean is dim")))

(deftest a-submenu-has-a-breadcrumb
  (let [d (view/draw (app-model @child :menu {:path [0] :cursor 1 :screen nil}) s64)]
    (is (some #{[:text 74 11 "<Feed" {:font :lcd5x7}]} d))
    (is (some #{[:text 74 20 "Back" {:font :lcd5x7}]} d))
    (is (some #{[:invert 72 28 56 9]} d))))

(deftest lights-off-inverts-the-room-only
  (let [d (view/draw (app-model (rules/act @child :lights 7200000)) s64)]
    (is (some #{[:invert 0 10 72 54]} d))))

(deftest poops-sick-and-sleep-in-the-status-bar
  (let [p (-> @child (assoc :poops [0 0]) (assoc :sick? true :sick-for 0))
        d (view/draw (app-model p) s64)]
    (is (some #{[:sprite :pet/poop 64 1]} d))
    (is (some #{[:text 72 1 "2" {:font :lcd5x7}]} d))
    (is (some #{[:sprite :pet/sick 84 1]} d))
    (is (some #{[:sprite :pet/poop 2 50]} d))
    (is (some #{[:sprite :pet/moon 96 1]} (view/draw (app-model (rules/set-wall @child 76200000 7200000)) s64)))))

(deftest the-egg-shows-its-hatching-progress
  (let [d (view/draw (app-model (rules/advance (rules/new-egg nil 1 0) 60000)) s64)]
    (is (some #{[:text 74 20 "Hatching" {:font :lcd5x7}]} d))
    (is (some #{[:fill 74 30 26 6]} d) "half way")))

(deftest every-state-passes-the-draw-checks-at-both-sizes
  (let [ps {:egg (rules/new-egg nil 1 0) :child @child :night (rules/set-wall @child 76200000 7200000)
            :dark (rules/act @child :lights 7200000) :full (assoc @child :poops [0 0 0 0] :sick? true :sick-for 0)
            :dead (rules/advance @child 99999999999)}
        menus [root {:path [0] :cursor 2 :screen nil} {:path [5] :cursor 1 :screen :status}
               {:path [5] :cursor 2 :screen :memorial} {:path [5] :cursor 3 :screen :bedtime}]]
    (doseq [screen [s64 s32] [k p] ps mn (if (#{:egg :dead} k) [root] menus)]
      (testing (str (:h screen) " " k " " mn)
        (is (nil? (checks/check-draw-list (view/draw (app-model p :menu mn :frame 1) screen))))))))

(deftest the-tiny-layout-has-the-room-full-width
  (let [d (view/draw (app-model @child) s32)]
    (is (some #{[:line 0 30 127 30]} d))
    (is (some #{[:text 0 0 "H2 J2" {:font :tiny}]} d))
    (is (some #{[:text 127 0 "Feed" {:font :tiny :align :right}]} d))))

(deftest no-panel-text-runs-past-the-screen
  (let [mem (vec (repeat 5 {:name "Juniper" :species :mote :form :scruffy :days 20 :generation 1 :cause :old-age}))
        ps [@child (rules/act @child :lights 7200000) (assoc @child :memorial mem :poops [0 0 0 0] :sick? true :sick-for 0)
            (rules/set-wall @child 76200000 7200000) (rules/new-egg nil 1 0) (rules/advance @child 99999999999)]
        menus [root {:path [0] :cursor 2 :screen nil} {:path [3] :cursor 2 :screen nil} {:path [5] :cursor 1 :screen :status}
               {:path [5] :cursor 2 :screen :memorial} {:path [5] :cursor 3 :screen :bedtime}]]
    (doseq [p ps mn menus
            [op x _ s o] (view/draw (app-model (assoc p :memorial mem) :menu mn) s64)
            :when (and (= :text op) (= :lcd5x7 (:font o)))]
      (is (<= (+ x (* 6 (count s))) 128) (str s " at " x)))))

;; SCR1-T5: the room stretches (CADR-0197). Poops, sick, asleep and the lights off at 160x120 and 200x120.
(deftest the-room-stretches-and-poops-never-cover-the-pet
  (doseq [w [160 200]]
    (let [scr {:w w :h 120 :depth 1 :layout :large}
          p (assoc @child :poops [1 2 3 4] :sick? true :asleep? true :lights? false)
          d (view/draw (app-model p) scr)
          rw (- w 56)
          pet-x (- (quot rw 2) 16)
          poops (remove #(= 1 (nth % 3)) (filter #(= [:sprite :pet/poop] (take 2 %)) d))]
      (testing w
        (is (nil? (checks/check-draw-list d)))
        (is (some #{[:line 0 114 (dec rw) 114]} d) "the floor 6 px over the bottom")
        (is (some #(and (= :sprite (first %)) (= pet-x (nth % 2)) (= 82 (nth % 3)) (= {:scale 2} (nth % 4 nil))) d) "the pet at 2x")
        (is (= 4 (count poops)))
        (is (every? #(<= (+ (nth % 2) 7) pet-x) poops) "every poop left of the pet")
        (is (some #{[:invert 0 10 rw 110]} d) "lights off: the room only")))))
