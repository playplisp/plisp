(ns plisp.timer-test
  "Timer: typed times, the countdown and its ring, the stopwatch, the Pomodoro, the key map."
  (:require [clojure.test :refer [deftest is]]
            [plisp.screen-fit :as fit]
            [plisp.timer :as t]))

(defn- start [] (assoc (first (t/init {:now 0})) :hold false))
(defn- ev [m e now] (t/update-fn m e {:now now}))
(defn- run [m & steps] (reduce (fn [m [e now]] (first (ev m e now))) m steps))
(defn- k [x now] [[:key x] now])

(deftest typing
  (is (= 90 (t/typed-seconds "130")))
  (is (= 3600 (t/typed-seconds "10000")))
  (is (= 99 (t/typed-seconds "99")))
  (is (= "1:30" (t/clock 90)))
  (is (= "1:00:00" (t/clock 3600)))
  (is (= "130" (:ds (run (start) (k :k/d1 0) (k :k/d3 0) (k :k/d0 0)))))
  (is (= "13" (:ds (run (start) (k :k/d1 0) (k :k/d3 0) (k :k/d0 0) (k :k/del 0)))))
  (is (= "" (:ds (run (start) (k :k/d0 0)))) "a leading 0 is nothing"))

(deftest turning-rolls-minutes-into-hours
  (let [m (run (start) [[:wheel/turn 59 :left] 0])]
    (is (= "59:00" (first (t/view-parts m))))
    (is (= "1:00:00" (first (t/view-parts (run m [[:wheel/turn 1 :left] 0])))))
    (is (= "0:00" (first (t/view-parts (run m [[:wheel/turn -70 :left] 0])))))))

(deftest counts-down-and-rings
  (let [m (run (start) (k :k/d5 0) [[:wheel/click] 1000])]
    (is (= 6000 (:end m)))
    (is (= "0:03" (first (t/view-parts (assoc m :now 3000)))))
    (is (= {:timer 2000} (t/subscriptions m)))
    (let [[r fx] (ev m [:timer] 6000)]
      (is (= 6000 (:ring r)))
      (is (= [[:chip/song t/alarm-song]] fx))
      (is (= {:frames 4} (t/subscriptions r)))
      (let [[s fx2] (ev r [:wheel/turn 1 :left] 7000)]
        (is (nil? (:ring s)))
        (is (= [[:chip/off]] fx2))
        (is (= "5" (:ds s)) "the turn only stopped it")))))

(deftest pause-and-stop
  (let [m (run (start) (k :k/d9 0) [[:wheel/click] 0] [[:wheel/click] 4000])]
    (is (= 5000 (:left m)))
    (is (= "0:05" (first (t/view-parts m))))
    (is (= 9000 (:end (run m [[:wheel/click] 4000]))))
    (is (= "0:09" (first (t/view-parts (run m (k :k/del 5000))))) "DEL stops a paused timer")))

(deftest stopwatch
  (let [m (run (start) (k :k/close 0) [[:wheel/click] 1000] [[:wheel/click] 63500])]
    (is (= :watch (:mode m)))
    (is (= "1:02.5" (first (t/view-parts m))))
    (is (= 0 (:acc (run m (k :k/del 64000)))))))

(deftest pomodoro
  (let [m (run (start) (k :k/open 0) [[:wheel/click] 0])]
    (is (= :pomo (:mode m)))
    (is (= "25:00" (first (t/view-parts m))))
    (let [[r fx] (ev m [:timer] (* 25 60 1000))]
      (is (= [:rest 1] [(:phase r) (:round r)]))
      (is (= [[:chip/song t/chime-song]] fx))
      (is (= "5:00" (first (t/view-parts r)))))))

(deftest hold-shift-for-the-map
  (let [m (run (start) (k :k/shift 100))]
    (is (= {:timer 500} (t/subscriptions m)))
    (is (t/showing-map? (run m [[:timer] 500])))
    (is (nil? (:sh (run m [[:key/up :k/shift] 600]))))))

(deftest the-demo-rings-again-and-again
  (let [rings (loop [m (first (t/init {:now 0})) late m now 0 i 0 n 0]
                (if (= i 200) n
                    (let [cx {:now now :rand (mod (* i 389) 1000) :late late}
                          p (t/demo m cx)
                          e (cond (= p :click) [:wheel/click] p [:key p] :else [:timer])
                          m2 (first (t/update-fn m e cx))]
                      (recur m2 m (+ now 700) (inc i) (if (and (:ring m2) (not (:ring m))) (inc n) n)))))]
    (is (<= 4 rings))))

(deftest stretches-to-160x120-and-200x120
  ;; SCR1-T3 (CADR-0197): every view fits each screen; "( )" sits at the right edge, the flash covers
  ;; the whole screen and the time is bigger than on 128 x 64.
  (let [rung (first (ev (run (start) (k :k/d5 0) [[:wheel/click] 1000]) [:timer] 6000))
        long-watch (run (start) (k :k/close 0) [[:wheel/click] 0] [[:wheel/click] (* 1000 (+ 36000 3599))])
        maps (for [mode [nil :k/close :k/open]]
               (run (cond-> (start) mode (run (k mode 0))) (k :k/shift 100) [[:timer] 500]))]
    (doseq [scr fit/screens
            m (concat [(start) rung long-watch (run (start) (k :k/open 0) [[:wheel/click] 0])] maps)]
      (is (= [] (fit/outside (t/draw m scr) scr)) (str (:w scr) "x" (:h scr) " " (:mode m))))
    (doseq [{:keys [w h] :as scr} fit/screens]
      (let [cmds (t/draw (start) scr)]
        (is (some #{[:text (dec w) 0 "( )" {:font :small :align :right}]} cmds))
        (is (= 6 (:scale (last (first (filter #(= :sprite (first %)) cmds)))))))
      (is (some #{[:invert 0 0 w h]} (t/draw rung scr))))))
