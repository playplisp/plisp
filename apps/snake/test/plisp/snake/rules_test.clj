(ns plisp.snake.rules-test
  "CRT1-T0 red tests for CRT1-T4 (apps/snake/CONTRACT.md §4, §7, §8). The properties are
  docs/design/clojure-apps.md §10 \"Tests\": body length = 3 + food eaten; no cell twice; the
  head never leaves the board while alive. They drive the app's own handlers with random event
  sequences, so they do not depend on how T4 splits the rules."
  (:require [clojure.test :refer [deftest is]]
            [clojure.test.check :as tc]
            [clojure.test.check.generators :as gen]
            [clojure.test.check.properties :as prop]
            [plisp.rand :as rand]
            [plisp.runner.core :as core]
            [plisp.snake.app :as app]
            [plisp.snake.rules :as rules]))

(defn- passes?
  "The :pass? of a quick-check result; an exception inside the property (a stub's \"not
  implemented\") is rethrown, so the report names it."
  [r]
  (when (instance? Throwable (:result r)) (throw (:result r)))
  (:pass? r))

(deftest the-board-comes-from-the-screen
  (is (= [32 15] (rules/board {:w 128 :h 64})))
  (is (= [32 7] (rules/board {:w 128 :h 32})))
  (is (= [40 16] (rules/board {:w 160 :h 68}))))

(deftest the-period-follows-the-score
  (is (= [200 200 166 142 125 111 100 100]
         (mapv rules/period [0 4 5 10 15 20 25 400]))))

(deftest a-digest-seed-is-its-first-4-bytes
  (is (= 16909060 (rules/digest->seed [1 2 3 4 5 6 7 8]))))

(deftest food-is-a-free-cell-chosen-by-rand-int
  ;; CONTRACT.md §4.5: free cells in row-major order; index from (rand/int seed (count free)).
  (let [body [[1 0] [0 0] [0 1]]
        m {:board [3 2] :body body :occupied (set body) :seed 777}
        free [[2 0] [1 1] [2 1]]
        [i s'] (rand/int 777 3)
        m' (rules/place-food m)]
    (is (= (nth free i) (:food m')))
    (is (= s' (:seed m')))))

(deftest a-full-board-has-no-food
  (let [body [[0 0] [1 0]]
        m (rules/place-food {:board [2 1] :body body :occupied (set body) :seed 5})]
    (is (nil? (:food m)))
    (is (= 5 (:seed m)))))

(deftest a-new-game-is-ready
  (let [m (rules/new-game [32 15] 4 99)]
    (is (= :ready (:state m)))
    (is (= [[16 7] [15 7] [14 7]] (:body m)))
    (is (= #{[16 7] [15 7] [14 7]} (:occupied m)))
    (is (= [:e [] 0 4 nil 0] ((juxt :dir :turns :score :best :next-step-at :flash) m)))))

(deftest migrate-never-throws
  (is (= {:v 1 :best 12} (app/migrate {:v 1 :best 12})))
  (doseq [bad [nil "x" 3 {} {:v 2 :best 12} {:v 1 :best -1} {:v 1 :best 1.5} {:v 1}]]
    (is (= {:v 1 :best 0} (app/migrate bad)))))

(deftest the-save-is-the-best-only
  (is (= {:v 1 :best 9} (app/->save (assoc (rules/new-game [32 15] 9 1) :score 3)))))

;; --- properties ------------------------------------------------------------------------------

(def ^:private gen-event
  (gen/frequency [[6 (gen/return [:frame])]
                  [2 (gen/fmap (fn [n] [:wheel/turn n]) (gen/elements [-2 -1 1 2]))]
                  [2 (gen/fmap (fn [k] [:key k]) (gen/elements [:k/open :k/close :k/d2 :k/d4 :k/d6 :k/d8]))]
                  [1 (gen/return [:wheel/click])]]))

(defn- run-timed [screen seed evs]
  ;; Time advances by dt before each event; the harness key carries it between steps.
  (let [cx (assoc core/default-cx :screen screen)
        [m0 _] ((:init app/snake) cx)
        m0 (rules/place-food (assoc m0 :seed seed :state :playing :next-step-at 200))]
    (loop [m m0, now 0, [[dt ev] & more] evs, out [m0]]
      (if-not ev
        out
        (let [now (+ now dt)
              [m' _] ((:update app/snake) m ev (assoc cx :now now))]
          (recur m' now more (conj out m')))))))

(defn- invariants? [m]
  (let [[cols rows] (:board m)
        [hx hy] (first (:body m))]
    (and (= (count (:body m)) (+ 3 (:score m)))
         (= (count (:body m)) (count (set (:body m))))
         (= (:occupied m) (set (:body m)))
         (or (= :dead (:state m)) (and (< -1 hx cols) (< -1 hy rows))))))

(deftest snake-properties-hold-at-128x64
  (is (passes? (tc/quick-check 150
                (prop/for-all [seed gen/nat
                               evs (gen/vector (gen/tuple (gen/choose 0 250) gen-event) 0 120)]
                  (every? invariants? (run-timed {:w 128 :h 64 :depth 1 :layout :tiny} seed evs)))))))

(deftest snake-properties-hold-at-128x32
  (is (passes? (tc/quick-check 100
                (prop/for-all [seed gen/nat
                               evs (gen/vector (gen/tuple (gen/choose 0 250) gen-event) 0 80)]
                  (every? invariants? (run-timed {:w 128 :h 32 :depth 1 :layout :tiny} seed evs)))))))
