(ns plisp.tally-test
  "Tally: counting, the double-click reset, undo, the SHIFT map and the save."
  (:require [clojure.test :refer [deftest is]]
            [plisp.screen-fit :as fit]
            [plisp.tally :as t]))

(defn- start [] (assoc (first (t/init {:now 0})) :hold false))
(defn- step [[m _] [ev now]] (t/update-fn m ev {:now now}))
(defn- run [m & evs] (first (reduce step [m []] (map (fn [e] (if (number? (last e)) [(pop e) (last e)] [e 0])) evs))))
(def add [:key :k/add])
(def sub [:key :k/sub])

(deftest counts
  (is (= 3 (:n (run (start) add add add))))
  (is (= 1 (:n (run (start) add add sub))))
  (is (= 0 (:n (run (start) sub))) "never below 0")
  (is (= 5 (:n (run (start) [:wheel/turn 5 :left]))))
  (is (= [[:chip/song t/up-song] [:store/put :tally/n {:v 1 :n 1}]] (second (t/update-fn (start) add {:now 0}))))
  (is (= [] (second (t/update-fn (start) sub {:now 0}))) "no sound when nothing moved"))

(deftest the-first-click-only-starts
  (let [m (first (t/init {:now 0}))]
    (is (:hold m))
    (is (= 0 (:n (run m add))) "the first key only starts")
    (is (= 1 (:n (run m add add))))))

(deftest reset-needs-two-clicks
  (let [m (run (start) add add)]
    (is (= 2 (:n (run m [:wheel/click 100]))))
    (is (= 0 (:n (run m [:wheel/click 100] [:wheel/click 600]))))
    (is (= 2 (:n (run m [:wheel/click 100] [:wheel/click 2000]))) "too slow: not a reset")))

(deftest undo-after-shift
  (let [m (run (start) add add add [:wheel/click 0] [:wheel/click 10])]
    (is (= 0 (:n m)))
    (is (= 3 (:n (run m [:key :k/shift 20] [:key/up :k/shift 50] [:key :k/del 60]))))
    (is (= 0 (:n (run m [:key :k/del 60]))) "DEL alone does nothing")))

(deftest hold-shift-for-the-map
  (let [m (run (start) [:key :k/shift 1000])]
    (is (not (t/showing-map? m)))
    (is (= {:timer 1400} (t/subscriptions m)))
    (let [m (run m [:timer 1400])]
      (is (t/showing-map? m))
      (is (= "KEYS" (nth (nth (t/draw m {:w 128 :h 64}) 2) 3)))
      (is (nil? (:sh (run m [:key/up :k/shift 1500]))) "looking at the map uses SHIFT up"))))

(deftest the-save
  (is (= 42 (:n (first (t/init {:now 0 :saved {:tally/n {:v 1 :n 42}}})))))
  (is (= 0 (:n (first (t/init {:now 0 :saved {:tally/n "junk"}}))))))

(deftest the-demo-ends
  (let [m (loop [m (start) now 0 i 0 resets 0]
            (if (= i 400) {:resets resets}
                (let [cx {:now now :rand (mod (* i 37) 1000) :late m}
                      p (t/demo m cx)
                      ev (cond (= p :click) [:wheel/click] p [:key p] :else nil)
                      m2 (if ev (first (t/update-fn m ev cx)) m)]
                  (recur m2 (+ now 350) (inc i) (if (and (pos? (:n m)) (zero? (:n m2))) (inc resets) resets)))))]
    (is (<= 3 (:resets m)) "the demo counts up and resets, again and again")))

(deftest a-chord-uses-up-shift
  (let [m (run (start) add add add add)]
    (is (= 3 (:n (run m [:key :k/shift 0] [:key :k/del 50] [:key/up :k/shift 100] [:key :k/del 150])))
        "SHIFT+DEL then DEL undoes once")))

(deftest stretches-to-160x120-and-200x120
  ;; SCR1-T3 (CADR-0197): every view fits each screen, the speaker sits at its right edge and the
  ;; count is drawn bigger than on 128 x 64.
  (doseq [scr fit/screens
          m [(start) (run (start) add add add) (assoc (start) :n 123456789) (run (start) [:key :k/shift 1000] [:timer 1400])]]
    (is (= [] (fit/outside (t/draw m scr) scr)) (str (:w scr) "x" (:h scr)))
    (let [cmds (t/draw (start) scr)]
      (is (some #(= [:sprite t/speaker (- (:w scr) 11) 0] (subvec % 0 4)) (filter #(= :sprite (first %)) cmds)))
      (is (= 6 (:scale (last (first (filter #(= t/digits (second %)) cmds)))))))))
