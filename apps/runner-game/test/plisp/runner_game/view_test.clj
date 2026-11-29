(ns plisp.runner-game.view-test
  "CRT1-T0 red tests for CRT1-T5: the draw list (apps/runner-game/CONTRACT.md §5) and the
  runner's draw checks at 128x64 and 128x32."
  (:require [clojure.test :refer [deftest is testing]]
            [plisp.runner-game.rules :as rules]
            [plisp.runner-game.view :as view]
            [plisp.runner.checks :as checks]))

(def s64 {:w 128 :h 64 :depth 1 :layout :tiny})
(def s32 {:w 128 :h 32 :depth 1 :layout :tiny})

(defn- run-at [screen] (assoc (rules/new-run screen 120 1 :running) :score 34 :dist 2200 :tick 4
                              :cacti [{:x 640 :kind :small} {:x 1600 :kind :large} {:x 2048 :kind :small}]))

(deftest the-ground-runner-cacti-and-score
  (let [d (view/draw (run-at s64) s64)]
    (is (= [:clear] (first d)))
    (is (some #{[:line 0 52 127 52]} d))
    (is (some #{[:sprite :runner/run-1 12 40]} d) "tick 4: frame 1")
    (is (some #{[:sprite :runner/cactus-small 40 42]} d))
    (is (some #{[:sprite :runner/cactus-large 100 38]} d))
    (is (not-any? #(= 128 (nth % 2 nil)) (filter #(= :sprite (first %)) d)) "x 2048 = 128 px: not drawn")
    (is (some #{[:text 127 1 "00034" {:font :lcd5x7 :align :right}]} d))
    (is (some #{[:text 0 1 "HI 00120" {:font :lcd5x7}]} d))))

(deftest the-runner-sprite-follows-the-state
  (let [m (run-at s64)]
    (is (some #{[:sprite :runner/hop 12 19]} (view/draw (assoc m :y 336) s64)))
    (is (some #{[:sprite :runner/dead 12 40]} (view/draw (assoc m :state :dead) s64)))
    (is (some #{[:sprite :runner/run-0 12 40]} (view/draw (assoc m :tick 8) s64)))
    (is (some #{[:sprite :runner/hop 12 0]} (view/draw (assoc (run-at s32) :y 336) s32)) "clamped")))

(deftest messages
  (doseq [[st msg] [[:ready "PRESS ANY KEY"] [:paused "PAUSED"] [:dead "GAME OVER"]]]
    (is (some #{[:text 64 22 msg {:font :lcd5x7 :align :center}]} (view/draw (assoc (run-at s64) :state st) s64)))))

(deftest every-state-passes-the-draw-checks-at-both-sizes
  (doseq [screen [s64 s32] st [:ready :running :paused :dead] y [0 336]]
    (testing (str (:h screen) " " st " " y)
      (is (nil? (checks/check-draw-list (view/draw (assoc (run-at screen) :state st :y y) screen)))))))

(def s160 {:w 160 :h 120 :depth 1 :layout :tiny})
(def s200 {:w 200 :h 120 :depth 1 :layout :tiny})

(deftest it-stretches-to-160x120-and-200x120
  (doseq [{:keys [w h] :as screen} [s160 s200]]
    (testing (str w "x" h)
      (let [d (view/draw (run-at screen) screen)
            ground (- h 12)]
        (is (some #{[:line 0 ground (dec w) ground]} d) "the ground spans the screen")
        (is (some #{[:text (dec w) 1 "00034" {:font :lcd5x7 :align :right}]} d) "the score at the right edge")
        (is (some #{[:sprite :runner/run-1 12 (- ground 12)]} d))
        (is (some #{[:text (quot w 2) (- (quot ground 2) 4) "PAUSED" {:font :lcd5x7 :align :center}]}
                  (view/draw (assoc (run-at screen) :state :paused) screen))
            "the message in the middle"))
      (doseq [st [:ready :running :paused :dead] y [0 336]]
        (is (nil? (checks/check-draw-list (view/draw (assoc (run-at screen) :state st :y y) screen))))))))
