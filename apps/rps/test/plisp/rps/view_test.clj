(ns plisp.rps.view-test
  "CRT1-T0 red tests for CRT1-T6: the draw list (apps/rps/CONTRACT.md §5), \"it does not cheat\"
  on screen, and the runner's draw checks at 128x64 and 128x32."
  (:require [clojure.test :refer [deftest is testing]]
            [plisp.rps.rules :as rules]
            [plisp.rps.view :as view]
            [plisp.runner.checks :as checks]))

(def s64 {:w 128 :h 64 :depth 1 :layout :tiny})
(def s32 {:w 128 :h 32 :depth 1 :layout :tiny})

(defn- choosing [] (assoc (rules/new-match {:won 4 :lost 2} 1) :round 2 :you 1 :calc 0 :cursor 1 :calc-pick :rock))
(defn- shown [] (assoc (choosing) :state :reveal :pick :paper :result :win :you 2 :reveal-until 9))
(defn- over [] (assoc (shown) :state :over :you 3 :calc 1 :reveal-until nil))

(deftest the-status-line
  (let [d (view/draw (choosing) s64)]
    (is (= [:clear] (first d)))
    (is (some #{[:text 0 0 "ROUND 2" {:font :lcd5x7}]} d))
    (is (some #{[:text 127 0 "1-0" {:font :lcd5x7 :align :right}]} d))
    (is (some #{[:line 0 9 127 9]} d))))

(deftest choosing-shows-a-question-mark-and-the-highlight
  (let [d (view/draw (choosing) s64)]
    (is (some #{[:text 96 28 "?" {:font :lcd5x7 :align :center}]} d))
    (doseq [x [2 44 86]] (is (some #{[:rect x 51 40 12]} d)))
    (is (some #{[:invert 44 51 40 12]} d))))

(deftest it-does-not-cheat-on-screen
  ;; In :choose the draw list is the same for every :calc-pick, at both sizes.
  (doseq [screen [s64 s32]]
    (is (apply = (for [p [:rock :paper :scissors]] (view/draw (assoc (choosing) :calc-pick p) screen))))))

(deftest a-shown-round-shows-both-throws
  (let [d (view/draw (shown) s64)]
    (is (some #{[:sprite :rps/paper 20 20]} d))
    (is (some #{[:sprite :rps/rock 84 20]} d))
    (is (some #{[:text 64 28 "YOU WIN" {:font :lcd5x7 :align :center}]} d))))

(deftest the-match-end
  (let [d (view/draw (over) s64)]
    (is (some #{[:text 64 20 "YOU WIN 3-1" {:font :lcd5x7 :align :center}]} d))
    (is (some #{[:text 64 32 "W 4 L 2" {:font :lcd5x7 :align :center}]} d))))

(deftest the-tiny-layout-is-three-short-lines
  (doseq [m [(choosing) (shown) (over)]]
    (let [d (view/draw m s32) texts (filter #(= :text (first %)) d)]
      (is (not-any? #(= :sprite (first %)) d))
      (is (<= 1 (count texts) 3))
      (is (every? #(<= (count (nth % 3)) 21) texts)))))

(deftest every-state-passes-the-draw-checks-at-both-sizes
  (doseq [screen [s64 s32] m [(choosing) (shown) (over)]]
    (testing (str (:h screen) " " (:state m))
      (is (nil? (checks/check-draw-list (view/draw m screen)))))))

;; SCR1-T5 (docs/plans/screen-160x120.md): the panel stretches to any screen (CADR-0197, plisp.view).
(def s160 {:w 160 :h 120 :depth 1 :layout :large})
(def s200 {:w 200 :h 120 :depth 1 :layout :large})

(defn- inside?
  "Every box-shaped command lies inside the screen."
  [{:keys [w h]} d]
  (every? (fn [[op x y bw bh]]
            (or (not (#{:rect :fill :invert} op)) (and (<= 0 x) (<= 0 y) (<= (+ x bw) w) (<= (+ y bh) h))))
          d))

(deftest the-panel-stretches-at-160x120-and-200x120
  (let [d (view/draw (choosing) s200)]
    (is (some #{[:text 199 0 "1-0" {:font :lcd5x7 :align :right}]} d))
    (is (some #{[:line 0 9 199 9]} d))
    (is (some #{[:text 50 11 "YOU" {:font :lcd5x7 :align :center}]} d))
    (is (some #{[:text 150 11 "CALC" {:font :lcd5x7 :align :center}]} d))
    (doseq [x [2 68 134]] (is (some #{[:rect x 107 64 12]} d)))
    (is (some #{[:invert 68 107 64 12]} d)))
  (let [d (view/draw (shown) s200)]
    (is (some #{[:sprite :rps/paper 38 48]} d))
    (is (some #{[:sprite :rps/rock 138 48]} d))
    (is (some #{[:text 100 56 "YOU WIN" {:font :lcd5x7 :align :center}]} d)))
  (doseq [screen [s160 s200] m [(choosing) (shown) (over)]]
    (testing (str (:w screen) " " (:state m))
      (is (nil? (checks/check-draw-list (view/draw m screen))))
      (is (inside? screen (view/draw m screen))))))
