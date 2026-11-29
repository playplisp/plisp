(ns plisp.snake.view-test
  "CRT1-T0 red tests for CRT1-T4: the draw list (apps/snake/CONTRACT.md §5) and the runner's
  draw checks (apps/runner/CONTRACT.md §4, §6) in every state at 128x64 and 128x32."
  (:require [clojure.test :refer [deftest is testing]]
            [plisp.runner.checks :as checks]
            [plisp.snake.rules :as rules]
            [plisp.snake.view :as view]))

(def s64 {:w 128 :h 64 :depth 1 :layout :tiny})
(def s32 {:w 128 :h 32 :depth 1 :layout :tiny})

(defn- game [screen] (assoc (rules/new-game (rules/board screen) 12 1) :food [0 0] :score 3))

(deftest the-draw-list-starts-clear-with-the-score-line
  (let [d (view/draw (game s64) s64)]
    (is (= [:clear] (first d)))
    (is (some #{[:text 0 0 "3" {:font :tiny}]} d))
    (is (some #{[:text 127 0 "HI 12" {:font :tiny :align :right}]} d))))

(deftest cells-are-3-px-fills-on-a-4-px-grid-under-the-score-line
  (let [d (view/draw (game s64) s64)]
    (is (some #{[:rect 0 4 3 3]} d) "food at [0 0]")
    (doseq [c [[:fill 64 32 3 3] [:fill 60 32 3 3] [:fill 56 32 3 3]]]
      (is (some #{c} d) (str c)))
    (is (= 3 (count (filter #(= :fill (first %)) d))))))

(deftest death-dithers-the-board-while-the-flash-lasts
  (let [dead (assoc (game s64) :state :dead :flash 3)]
    (is (some #{[:dither 0 4 128 60 8]} (view/draw dead s64)))
    (is (not-any? #(= :dither (first %)) (view/draw (assoc dead :flash 0) s64))))
  (is (some #{[:dither 0 4 128 28 8]} (view/draw (assoc (game s32) :state :dead :flash 4) s32))))

(deftest messages-show-in-the-states-that-have-one
  (doseq [[st word] [[:ready "SNAKE"] [:paused "PAUSED"] [:dead "GAME OVER"]]]
    (is (some #(and (= :text (first %)) (= word (nth % 3))) (view/draw (assoc (game s64) :state st) s64))
        (str st))))

(deftest every-state-passes-the-draw-checks-at-both-sizes
  (doseq [screen [s64 s32] st [:ready :playing :paused :dead]]
    (testing (str (:h screen) " " st)
      (is (nil? (checks/check-draw-list (view/draw (assoc (game screen) :state st :flash 2) screen)))))))

(deftest a-full-board-stays-under-the-command-limit
  (let [[c r] (rules/board s64)
        body (vec (for [y (range r) x (range c)] [x y]))
        m (assoc (game s64) :body body :occupied (set body) :food nil :state :dead :flash 1)]
    (is (nil? (checks/check-draw-list (view/draw m s64))))))
