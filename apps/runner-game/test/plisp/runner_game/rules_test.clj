(ns plisp.runner-game.rules-test
  "CRT1-T0 red tests for CRT1-T5 (apps/runner-game/CONTRACT.md §4, §7; runner-design.md §4). The
  property is the plan's (§6): the score never goes down within a run. It drives the app's own
  handlers with random key and frame sequences."
  (:require [clojure.test :refer [deftest is]]
            [clojure.test.check :as tc]
            [clojure.test.check.generators :as gen]
            [clojure.test.check.properties :as prop]
            [plisp.runner-game.app :as app]
            [plisp.runner-game.rules :as rules]
            [plisp.runner.core :as core]))

(defn- passes?
  "The :pass? of a quick-check result; an exception inside the property (a stub's \"not
  implemented\") is rethrown, so the report names it."
  [r]
  (when (instance? Throwable (:result r)) (throw (:result r)))
  (:pass? r))

(def s64 {:w 128 :h 64 :depth 1 :layout :tiny})

(deftest speed-rises-every-50-points-to-64
  (is (= [32 32 34 36 60 64 64] (mapv rules/speed [0 49 50 100 749 800 5000]))))

(deftest the-ground-comes-from-the-screen
  ;; (ASK-0046) h − 12, or h − 4 under 48 px.
  (is (= 52 (rules/ground s64)))
  (is (= 28 (rules/ground {:w 128 :h 32})))
  (is (= 56 (rules/ground {:w 160 :h 68}))))

(deftest a-new-run
  (is (= {:state :ready :w 128 :ground 52 :y 0 :vy 0 :dist 0 :speed 32 :score 0 :best 9
          :cacti [] :gap 512 :seed 5 :tick 0 :next-tick-at nil :dead-at nil}
         (rules/new-run s64 9 5 :ready))))

(deftest the-hop-arc-is-13-ticks
  (let [m (rules/hop (assoc (rules/new-run s64 0 1 :running) :gap 100000))
        ys (->> (iterate (comp first rules/tick) m) rest (take 13) (mapv :y))]
    (is (= [96 176 240 288 320 336 336 320 288 240 176 96 0] ys))))

(deftest a-hop-starts-only-from-the-ground
  (let [m (rules/new-run s64 0 1 :running)]
    (is (= 96 (:vy (rules/hop m))))
    (is (= (assoc m :y 10 :vy -16) (rules/hop (assoc m :y 10 :vy -16))))))

(deftest touching-uses-the-boxes
  ;; CONTRACT.md §4.4: runner x [208, 336) sub; small 6x10, large 8x14 px.
  (let [m (rules/new-run s64 0 1 :running)]
    (is (rules/touching? m {:x 335 :kind :small}))
    (is (not (rules/touching? m {:x 336 :kind :small})))
    (is (rules/touching? m {:x 113 :kind :small}))
    (is (not (rules/touching? m {:x 112 :kind :small})))
    (is (not (rules/touching? m {:x 80 :kind :large})))
    (is (rules/touching? (assoc m :y 159) {:x 300 :kind :small}))
    (is (not (rules/touching? (assoc m :y 160) {:x 300 :kind :small})))
    (is (rules/touching? (assoc m :y 223) {:x 300 :kind :large}))
    (is (not (rules/touching? (assoc m :y 224) {:x 300 :kind :large})))))

(deftest migrate-never-throws
  (is (= {:v 1 :best 3} (app/migrate {:v 1 :best 3})))
  (doseq [bad [nil {:v 1 :best -2} {:v 3 :best 3} "s" {:best 3}]]
    (is (= {:v 1 :best 0} (app/migrate bad)))))

(def ^:private gen-event
  (gen/frequency [[8 (gen/return [:frame])]
                  [3 (gen/fmap (fn [k] [:key k]) (gen/elements [:k/d1 :k/eq :k/c :k/open]))]
                  [1 (gen/return [:wheel/click])]
                  [1 (gen/return [:app/resume])]]))

(defn- run [seed evs]
  (let [cx (assoc core/default-cx :screen s64)
        [m0 _] ((:init app/runner) cx)
        m0 (assoc m0 :seed seed)]
    (loop [m m0, now 0, [[dt ev] & more] evs, out [m0]]
      (if-not ev
        out
        (let [now (+ now dt) [m' _] ((:update app/runner) m ev (assoc cx :now now))]
          (recur m' now more (conj out m')))))))

(defn- never-down?
  "Within each run (a run ends when :dist falls back to 0 at a restart), :score never decreases,
  and it is always (quot dist 64)."
  [ms]
  (every? (fn [[a b]] (or (zero? (:dist b)) (<= (:score a) (:score b)))) (partition 2 1 ms)))

(deftest the-score-never-goes-down-within-a-run
  (is (passes? (tc/quick-check 150
                (prop/for-all [seed gen/nat
                               evs (gen/vector (gen/tuple (gen/choose 0 120) gen-event) 0 200)]
                  (let [ms (run seed evs)]
                    (and (never-down? ms)
                         (every? #(= (:score %) (quot (:dist %) 64)) ms)
                         (every? #(and (integer? (:y %)) (>= (:y %) 0) (integer? (:dist %))) ms))))))))
