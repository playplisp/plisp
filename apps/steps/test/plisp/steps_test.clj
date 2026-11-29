(ns plisp.steps-test
  "Steps: step keys, knobs, held-step edits, the song text and its resend on the beat."
  (:require [clojure.test :refer [deftest is]]
            [clojure.string :as str]
            [plisp.screen-fit :as fit]
            [plisp.steps :as s]))

(defn- start [] (assoc (first (s/init {:now 0})) :hold false))
(defn- ev [m e now] (s/update-fn m e {:now now}))
(defn- run [m & steps] (reduce (fn [m [e now]] (first (ev m e now))) m steps))
(defn- steps-of [m v] (:steps (get (:voices m) v)))

(deftest note-names
  (is (= "C4" (s/note-name 60)))
  (is (= "C#5" (s/note-name 73)))
  (is (= "B7" (s/note-name 107))))

(deftest tapping-an-empty-step-fills-it-and-a-tap-clears-it
  (let [m (run (start) [[:key :k/d8] 0] [[:key/up :k/d8] 50])]
    (is (= 72 (get (steps-of m 0) 1)) "step 2 gets the voice's last note")
    (let [m2 (run m [[:key :k/d8] 100] [[:key/up :k/d8] 150])]
      (is (nil? (get (steps-of m2 0) 1)) "a second tap clears it"))))

(deftest holding-a-step-and-turning-edits-only-that-step
  (let [m (run (start) [[:key :k/d7] 0] [[:wheel/turn 2 :left] 10] [[:key/up :k/d7] 20])]
    (is (= 74 (get (steps-of m 0) 0)) "C5 up two semitones")
    (is (= 76 (get (steps-of m 0) 2)) "other steps stay")
    (is (= 74 (get (steps-of m 0) 0)) "the release after a turn keeps the step")))

(deftest turning-with-nothing-held-moves-the-whole-voice
  (let [m (run (start) [[:wheel/turn -12 :left] 0])]
    (is (= 60 (get (steps-of m 0) 0)))
    (is (= 64 (get (steps-of m 0) 2)))
    (is (nil? (get (steps-of m 0) 1)))))

(deftest clicking-a-knob-picks-the-next-setting
  (let [m (start)]
    (is (= :pitch (s/setting m 0)))
    (is (= :vol (s/setting m 1)))
    (let [m (run m [[:wheel/click :right] 0] [[:wheel/turn 2 :right] 0])]
      (is (= :decay (s/setting m 1)))
      (is (= 5 (:decay (get (:voices m) 0)))))))

(deftest shift-then-a-step-sets-the-loop-length
  (let [m (run (start) [[:key :k/shift] 0] [[:key :k/d4] 10])]
    (is (= 5 (:len (get (:voices m) 0))))
    (is (false? (:shift m)))))

(deftest the-song-rotates-each-voice-to-the-current-step
  (let [m (start)
        t (s/song-text m 0)
        t3 (s/song-text m 3)]
    (is (str/starts-with? t "tempo=113 step=16 loop\npulse1: duty=25 vol=12 decay=3 C5 - E5 G5"))
    (is (= 48 (s/song-length m)) "16, 16, 12 and 8 line up after 48 steps")
    (is (str/includes? t3 "pulse1: duty=25 vol=12 decay=3 G5 - C6"))
    (is (str/includes? t3 "noise: - S - H H K - H"))))

(deftest play-sends-the-song-and-an-edit-resends-on-the-next-step
  (let [[m fx] (ev (start) [:key :k/eq] 1000)]
    (is (:playing m))
    (is (= :chip/song (ffirst fx)))
    (is (= {:frames 10} (s/subscriptions m)))
    (let [[m2 fx2] (ev m [:wheel/turn 1 :right] 1200)]     ; 8 ticks = 133.3 ms, so step 2 starts at 1267
      (is (= [] fx2))
      (is (= 1267 (:timer (s/subscriptions m2))))
      (let [[m3 fx3] (ev m2 [:timer] 1267)]
        (is (= 1 (count fx3)))
        (is (str/includes? (second (first fx3)) "pulse1: duty=25 vol=13 decay=3 E5 G5"))
        (is (nil? (:resend-at m3)))
        (is (= 3200 (:timer (s/subscriptions m3))) "the save is still pending")
        (let [[_ fx4] (ev m3 [:timer] 3200)]
          (is (= :store/put (ffirst fx4))))))))

(deftest stop-silences
  (let [m (run (start) [[:key :k/eq] 0])
        [m2 fx] (ev m [:key :k/eq] 500)]
    (is (not (:playing m2)))
    (is (= [[:chip/off]] fx))))

(deftest a-saved-pattern-comes-back
  (let [m (run (start) [[:wheel/turn 3 :left] 0])
        saved {:v 1 :voices (:voices m) :tempo 150}
        m2 (first (s/init {:now 0 :saved {:steps/pattern saved}}))]
    (is (= (:voices m) (:voices m2)))
    (is (= 150 (:tempo m2)))))

(deftest views-draw
  (let [m (assoc (run (start) [[:key :k/eq] 0]) :now 1000)]
    (is (vector? (s/draw m {:w 128 :h 64})))
    (is (some #(= [:text 5 11 "C5"] %) (s/draw m {:w 128 :h 64})))
    (is (vector? (s/draw (assoc m :view :all) {:w 128 :h 64})))))

(deftest the-click-that-closes-the-instructions-changes-nothing
  (let [m (first (s/init {:now 0}))
        m2 (run m [[:wheel/click :right] 0])]
    (is (= :vol (s/setting m2 1)))
    (is (= :decay (s/setting (run m2 [[:wheel/click :right] 0]) 1)))))

(deftest the-left-click-moves-only-the-left-knob
  (let [m (run (start) [[:wheel/click :left] 0])]
    (is (= :duty (s/setting m 0)))
    (is (= :vol (s/setting m 1)))))

(deftest the-app-keeps-the-engines-tempo
  (is (= 8 (s/ticks 113)))
  (doseq [t s/tempos]
    (is (= t (Math/round (/ 900.0 (s/ticks t)))) "each tempo is 900 / its ticks"))
  (let [m (assoc (run (start) [[:key :k/eq] 0]) :now 10000)]
    (is (= 75 (s/global-step m)) "10 s at 133.3 ms a step")
    (is (= 10000 (s/step-at m 75)))))

(deftest a-tempo-change-keeps-the-step
  (let [m (run (start) [[:key :k/eq] 0])
        [m2] (ev m [:wheel/click :right] 10000)
        [m2] (ev m2 [:wheel/click :right] 10000)
        [m2] (ev m2 [:wheel/click :right] 10000)
        _ (is (= :tempo (s/setting m2 1)))
        [m3] (ev m2 [:wheel/turn 1 :right] 10000)]
    (is (= 129 (:tempo m3)))
    (is (= 75 (s/global-step m3)))))

(deftest a-song-always-fits-and-long-loops-resend-before-they-wrap
  (let [m (update-in (start) [:voices 0 :len] dec)]           ; 15, 16, 12, 8: they line up after 240
    (is (= 240 (s/loop-lcm m)))
    (is (= 192 (s/song-length m)))
    (is (<= (+ 44 3 (* 16 192) 102) 3584) "SNG1 size of the longest song")
    (let [[m2] (ev m [:key :k/eq] 0)]
      (is (= (s/step-at m2 192) (:resend-at m2)) "resent where the song would wrap")
      (let [[m3 fx] (ev m2 [:timer] (:resend-at m2))]
        (is (= 1 (count fx)))
        (is (str/includes? (second (first fx)) "pulse1: duty=25 vol=12 decay=3 F5 - E5"))
        (is (= (s/step-at m3 384) (:resend-at m3)))))))

(deftest a-whole-voice-transpose-keeps-its-intervals
  (let [m (assoc-in (start) [:voices 0 :steps] (vec (concat [36 40] (repeat 14 nil))))
        m2 (run m [[:wheel/turn -3 :left] 0] [[:wheel/turn 2 :left] 0])]
    (is (= [38 42] (take 2 (steps-of m2 0))))))

(deftest a-function-key-cancels-shift
  (let [m (run (start) [[:key :k/shift] 0] [[:key :k/close] 0] [[:key :k/d4] 0])]
    (is (= 16 (:len (get (:voices m) 0))))
    (is (some? (get (steps-of m 0) 3)))))

(defn- host-demo
  "Plays the demo as the host does: one held key, let go when the player wants another; a click
  is a wheel click. Returns the screens it drew and the models it passed through."
  [n]
  (loop [m (first (s/init {:now 0})) late m held nil now 0 i 0 views #{} ms [] seed 7]
    (if (= i n) [views ms]
        (let [seed (mod (+ (* seed 1103515245) 12345) 2147483648)
              cx {:now now :rand (mod (quot seed 65536) 1000) :late late}
              p (s/demo m cx)
              want (when (and p (not= p :click)) p)
              evs (concat (when (and held (not= held want)) [[:key/up held]])
                          (when (and want (not= held want)) [[:key want]])
                          (when (= p :click) [[:wheel/click]])
                          [[:timer]])
              m2 (reduce (fn [m e] (first (s/update-fn m e {:now now}))) m evs)]
          (recur m2 m want (+ now 400) (inc i) (conj views (s/draw m2 {:w 128 :h 64})) (conj ms m2) seed)))))

(deftest the-demo-plays-and-keeps-changing
  (let [[views ms] (host-demo 300)]
    (is (:playing (last ms)) "it starts the loop and never stops it")
    (is (< 40 (count views)) "the screen keeps changing")
    (is (some #(= :all (:view %)) ms) "it visits the overview")
    (is (< 1 (count (set (map :cur ms)))) "it visits other voices")
    (is (every? (fn [m] (<= 3 (count (filter some? (:steps (first (:voices m))))) 12)) ms)
        "the lead never empties or fills")))

(deftest stretches-to-160x120-and-200x120
  ;; SCR1-T3 (CADR-0197): both views fit each screen; the knob panels sit at its edges, the gauges
  ;; run its height and the 4 x 4 grid of steps grows to fill the middle.
  (let [m (assoc (run (start) [[:key :k/eq] 0] [[:key :k/d8] 100] [[:key :k/shift] 120]) :now 1000)
        views (for [cur [0 3] all? [false true] shift? [false true]]
                (cond-> (assoc m :cur cur :shift shift?) all? (assoc :view :all)))]
    (doseq [scr fit/screens x (cons (start) views)]
      (is (= [] (fit/outside (s/draw x scr) scr)) (str (:w scr) "x" (:h scr) " " (:view x) " voice " (:cur x))))
    (doseq [{:keys [w h] :as scr} fit/screens]
      (let [cmds (s/draw (dissoc m :shift) scr)]
        (is (some #{[:fill (- w 31) 0 31 9]} cmds) "the right panel at the right edge")
        (is (some #{[:rect (- w 4) 10 4 (- h 10)]} cmds) "its gauge runs the height")
        (is (some #(and (= :rect (first %)) (< 16 (nth % 3))) cmds) "steps bigger than 16 px"))
      (is (some #(and (= :rect (first %)) (= 15 (second %)) (<= (- w 16) (+ 15 (nth % 3)) w)) (s/draw (assoc m :view :all) scr))
          "the overview's rows span the width"))))
