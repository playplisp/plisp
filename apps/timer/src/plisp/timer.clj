(ns plisp.timer
  "Timer: a countdown, a stopwatch and a Pomodoro, for the desk. ( and ) change which.
  Countdown: type the time (1 3 0 is 1:30) or turn for minutes; click starts and pauses; DEL
  takes back a digit, or stops a paused timer. At zero a tune repeats and the screen flashes
  until any key, click or turn. Stopwatch: click starts and stops, DEL clears. Pomodoro: 25
  minutes of work, 5 of rest (15 after four), with a chime between. Hold SHIFT for the keys."
  (:require [plisp.app :refer [defapp]]
            [plisp.game :refer [defsprite]]
            [plisp.view :as v]))

(defsprite digits
  ["XXX" "X.X" "X.X" "X.X" "XXX"] [".X." "XX." ".X." ".X." "XXX"] ["XXX" "..X" "XXX" "X.." "XXX"]
  ["XXX" "..X" ".XX" "..X" "XXX"] ["X.X" "X.X" "XXX" "..X" "..X"] ["XXX" "X.." "XXX" "..X" "XXX"]
  ["XXX" "X.." "XXX" "X.X" "XXX"] ["XXX" "..X" ".X." ".X." ".X."] ["XXX" "X.X" "XXX" "X.X" "XXX"]
  ["XXX" "X.X" "XXX" "..X" "XXX"] ["..." "X.." "..." "X.." "..."] ["..." "..." "..." "..." "X.."])

(def map-ms 400)
(def most-s (+ (* 99 3600) (* 59 60) 59))
(def work-s (* 25 60))
(def rest-s (* 5 60))
(def long-rest-s (* 15 60))

(def alarm-song
  "tempo=150 step=16 loop
pulse1: duty=25 vol=8 decay=3 E6 C6 E6 C6 G6 - - - E6 C6 E6 C6 G6 - - - - - - - - - - - - - - - - -")

(def chime-song "tempo=120 step=16\npulse1: duty=50 vol=7 decay=4 G5 C6 E6 _")

(def modes [:timer :watch :pomo])
(def mode-names {:timer "TIMER" :watch "STOPWATCH" :pomo "POMODORO"})

;; ---- SHIFT: held, it shows the key map

(defn- shift-down [m now] (assoc m :sh {:at now :down true}))
(defn- shift-up [m] (assoc m :sh nil))
(defn showing-map? [m]
  (let [sh (:sh m)] (boolean (and sh (>= (- (:now m) (:at sh)) map-ms)))))

;; ---- time as text

(defn- two [n] (if (< n 10) (str "0" n) (str n)))

(defn clock
  "s seconds as h:mm:ss, m:ss or 0:ss."
  [s]
  (let [h (quot s 3600) mi (quot (rem s 3600) 60) se (rem s 60)]
    (if (pos? h) (str h ":" (two mi) ":" (two se)) (str mi ":" (two se)))))

(defn typed-seconds
  "Typed digits, read from the right as seconds, minutes, hours: \"130\" is 90."
  [ds]
  (let [n (if (empty? ds) 0 (reduce (fn [a c] (+ (* a 10) (- (int c) 48))) 0 ds))
        se (rem n 100) mi (rem (quot n 100) 100) h (quot n 10000)]
    (min most-s (+ (* h 3600) (* mi 60) se))))

(defn- digits-of
  "Seconds as the digits that type them: 90 is \"130\"."
  [s]
  (let [h (quot s 3600) mi (quot (rem s 3600) 60) se (rem s 60)
        n (+ (* h 10000) (* mi 100) se)]
    (if (zero? n) "" (str n))))

(defn- ceil-s [ms] (quot (+ ms 999) 1000))

;; ---- the countdown

(defn- left-ms [m now]
  (cond (:end m) (max 0 (- (:end m) now))
        (:left m) (:left m)
        :else (* 1000 (typed-seconds (:ds m)))))

(defn- start-stop [m now]
  (cond (:end m) (assoc m :end nil :left (- (:end m) now))
        (:left m) (assoc m :end (+ now (:left m)) :left nil)
        (pos? (typed-seconds (:ds m))) (assoc m :end (+ now (* 1000 (typed-seconds (:ds m)))))
        :else m))

(defn- countdown-key [m k now]
  (let [d (get {:k/d0 0 :k/d1 1 :k/d2 2 :k/d3 3 :k/d4 4 :k/d5 5 :k/d6 6 :k/d7 7 :k/d8 8 :k/d9 9} k)
        idle (not (or (:end m) (:left m)))]
    (cond
      (and d idle) (assoc m :ds (let [ds (str (:ds m) d)] (if (> (count ds) 6) (:ds m) (if (= ds "0") "" ds))))
      (and (= k :k/del) idle) (assoc m :ds (if (empty? (:ds m)) "" (subs (:ds m) 0 (dec (count (:ds m))))))
      (and (= k :k/del) (:left m)) (assoc m :left nil)
      (= k :k/eq) (start-stop m now)
      :else m)))

(defn- turn-minutes [m n]
  (if (or (:end m) (:left m))
    m
    (assoc m :ds (digits-of (max 0 (min most-s (+ (typed-seconds (:ds m)) (* 60 n))))))))

;; ---- the stopwatch

(defn- watch-ms [m now] (+ (:acc m) (if (:since m) (- now (:since m)) 0)))

(defn- watch-toggle [m now]
  (if (:since m)
    (assoc m :acc (watch-ms m now) :since nil)
    (assoc m :since now)))

;; ---- the Pomodoro

(defn- phase-s [m] (if (= :work (:phase m)) work-s (if (zero? (rem (:round m) 4)) long-rest-s rest-s)))

(defn- pomo-left [m now]
  (cond (:p-end m) (max 0 (- (:p-end m) now))
        (:p-left m) (:p-left m)
        :else (* 1000 (phase-s m))))

(defn- pomo-toggle [m now]
  (if (:p-end m)
    (assoc m :p-end nil :p-left (- (:p-end m) now))
    (assoc m :p-end (+ now (pomo-left m now)) :p-left nil)))

(defn- next-phase
  "The phase ended at `at`: the next starts at once."
  [m at]
  (let [m (if (= :work (:phase m)) (assoc m :phase :rest) (assoc m :phase :work :round (inc (:round m))))]
    (assoc m :p-end (+ at (* 1000 (phase-s m))) :p-left nil :flash-until (+ at 2000))))

;; ---- time passes

(defn tick
  "What the clock does by itself at `now`: the countdown rings, a Pomodoro phase turns over."
  [m now]
  (cond
    (and (:end m) (<= (:end m) now))
    [(assoc m :end nil :left nil :ring now) [[:chip/song alarm-song]]]
    (and (:p-end m) (<= (:p-end m) now))
    [(next-phase m (:p-end m)) [[:chip/song chime-song]]]
    :else [m []]))

;; ---- events

(defn init [cx]
  [{:mode :timer :ds "" :end nil :left nil :ring nil
    :acc 0 :since nil
    :phase :work :round 1 :p-end nil :p-left nil :flash-until nil
    :sh nil :now (:now cx) :hold true} []])

(defn- switch [m d]
  (let [i (loop [i 0] (if (= (get modes i) (:mode m)) i (recur (inc i))))]
    (assoc m :mode (get modes (mod (+ i d) (count modes))))))

(defn- act
  "A key (or :click, or a turn of n) in the mode in front."
  [m k now]
  (cond
    (= k :k/open) (switch m -1)
    (= k :k/close) (switch m 1)
    (= :timer (:mode m)) (if (integer? k) (turn-minutes m k) (countdown-key m (if (= k :click) :k/eq k) now))
    (= :watch (:mode m)) (cond (or (= k :click) (= k :k/eq)) (watch-toggle m now)
                               (and (= k :k/del) (not (:since m))) (assoc m :acc 0)
                               :else m)
    :else (cond (or (= k :click) (= k :k/eq)) (pomo-toggle m now)
                (and (= k :k/del) (not (:p-end m))) (assoc m :phase :work :round 1 :p-left nil)
                :else m)))

(defn update-fn
  "Handles one event. The first click only closes the instructions.
  While it rings, any key, click or turn stops it and does nothing else."
  [m ev cx]
  (let [now (:now cx)
        [m fx] (tick (assoc m :now now) now)
        tag (first ev)
        k (second ev)
        input (cond (= tag :wheel/turn) k
                    (= tag :wheel/click) :click
                    (= tag :key) k
                    :else nil)]
    (cond
      (= tag :app/resume) [(assoc m :hold true :sh nil) fx]
      (and (= tag :key/up) (= k :k/shift)) [(shift-up m) fx]
      (nil? input) [m fx]
      (= k :k/shift) [(shift-down m now) fx]
      (:ring m) [(assoc m :ring nil :hold false) (conj fx [:chip/off])]
      (:hold m) [(assoc m :hold false) fx]
      :else [(act m input now) fx])))

(defn subscriptions [m]
  (let [now (:now m)
        next-s (fn [end] (+ now (let [r (rem (- end now) 1000)] (if (pos? r) r 1000))))
        sh (:sh m)]
    (cond
      (:ring m) {:frames 4}
      (and sh (not (showing-map? m))) {:timer (+ (:at sh) map-ms)}
      (and (= :watch (:mode m)) (:since m)) {:frames 10}
      (and (:flash-until m) (< now (:flash-until m))) {:frames 4}
      ;; the next whole second of whichever clock runs, so the screen and the ring are on time
      (:end m) {:timer (if (and (:p-end m) (< (:p-end m) (:end m))) (next-s (:p-end m)) (next-s (:end m)))}
      (:p-end m) {:timer (next-s (:p-end m))}
      :else {})))

;; ---- drawing

(defn- glyph [c] (cond (= c \:) 10 (= c \.) 11 :else (- (int c) 48)))
(defn- glyph-w [c k] (if (or (= c \:) (= c \.)) (* 2 k) (* 4 k)))
(defn- text-w [s k] (- (reduce + (map #(glyph-w % k) s)) k))

(defn- scale-for
  "The biggest scale of the big font that fits: 4 on 128 x 64, 6 from 120 tall, less for a long time."
  [s scr]
  (loop [k (max 4 (min 6 (quot (:h scr) 20)))]
    (if (or (<= k 1) (<= (text-w s k) (- (:w scr) 4))) k (recur (dec k)))))

(defn- big-text
  "Digits, : and . in the big font at scale k, centered on x, top at y."
  [s k x y]
  (loop [cs (seq s) at (- x (quot (text-w s k) 2)) out []]
    (if cs
      (let [c (first cs)]
        (recur (next cs) (+ at (glyph-w c k)) (conj out [:sprite digits at y {:frame (glyph c) :scale k}])))
      out)))

(def key-maps
  {:timer ["0-9  TYPE 130 = 1:30" "TURN  MINUTES" "CLICK START, PAUSE" "DEL  BACK, STOP" "( )  WATCH, POMO"]
   :watch ["CLICK START, STOP" "DEL  CLEAR" "( )  TIMER, POMO"]
   :pomo  ["CLICK START, PAUSE" "DEL  START OVER" "25 WORK, 5 REST" "( )  TIMER, WATCH"]})

(defn- edge
  "Dots kept clear at the top and the sides: none at 128 x 64 (the title sits on row 0), 3 once the screen
  is the 200 x 120 panel's size."
  [scr]
  (if (>= (:h scr) v/min-h) 3 0))

(defn- draw-map [m scr]
  (let [lines (get key-maps (:mode m))
        x0 (v/x scr :center (dec (* 6 (apply max (map count lines)))))]
    (into [[:clear] [:fill (edge scr) (edge scr) (- (:w scr) (* 2 (edge scr))) 11] [:text (v/x scr :center 0) (inc (edge scr)) "KEYS" {:align :center :ink :white}]]
          (map-indexed (fn [i s] [:text (max 1 x0) (+ 13 (edge scr) (* 9 i)) s {:font :small}]) lines))))

(defn- watch-text [ms]
  (let [s (quot ms 1000) t (quot (rem ms 1000) 100)]
    (str (clock s) "." t)))

(defn view-parts
  "The big text and the line under it."
  [m]
  (let [now (:now m)]
    (cond
      (:ring m) ["0:00" "TIME'S UP: ANY KEY"]
      (= :timer (:mode m))
      (let [ms (left-ms m now)]
        [(clock (ceil-s ms))
         (cond (:end m) "click to pause" (:left m) "paused: DEL stops" (empty? (:ds m)) "type a time or turn"
               :else "click to start")])
      (= :watch (:mode m))
      [(watch-text (watch-ms m now)) (if (:since m) "click to stop" "click to start")]
      :else
      [(clock (ceil-s (pomo-left m now)))
       (str (if (= :work (:phase m)) "WORK " "REST ") (:round m) (if (:p-end m) "" "  click to go"))])))

(defn draw [m scr]
  (if (showing-map? m)
    (draw-map m scr)
    (let [[big line] (view-parts m)
          line (if (:hold m) "click to go on" line)
          mid (v/x scr :center 0)
          line-y (v/y scr :bottom 7 (+ 13 (edge scr)))
          k (scale-for big scr)
          ;; the big time in the middle of the space between the title line and `line`
          big-y (+ 8 (quot (- line-y 8 (* 5 k)) 2))
          out (-> [[:clear] [:text (max 1 (edge scr)) (edge scr) (get mode-names (:mode m)) {:font :small}]
                   [:text (v/x scr :right 0 (max 1 (edge scr))) (edge scr) "( )" {:font :small :align :right}]]
                  (into (big-text big k mid big-y))
                  (conj [:text mid line-y line {:align :center :font :small}])
                  (conj [:text mid (v/y scr :bottom 7 (+ 2 (edge scr))) "hold SHIFT for keys" {:align :center :font :small}]))
          flash (or (and (:ring m) (even? (quot (- (:now m) (:ring m)) 250)))
                    (and (:flash-until m) (< (:now m) (:flash-until m)) (even? (quot (:now m) 250))))]
      (if flash (conj out [:invert 0 0 (:w scr) (:h scr)]) out))))

;; ---- the demo: sets a few seconds, starts, lets it ring a moment, stops it, and goes again

(defn demo
  [m cx]
  (cond
    (:hold m) :click
    (not= :timer (:mode m)) :k/open
    (:ring m) (if (:ring (:late cx)) :k/eq nil)
    (or (:end m) (:left m)) nil
    (empty? (:ds m)) (get [:k/d3 :k/d4 :k/d5 :k/d6] (quot (:rand cx) 250))
    (= (:ds m) (:ds (:late cx))) :click
    :else nil))

(defapp timer
  {:id :plisp/timer :name "Timer" :version 1 :demo-every 700
   :help {:lines ["TYPE 1 3 0 FOR 1:30" "OR TURN FOR MINUTES" "CLICK  START, PAUSE" "( )  STOPWATCH, POMO" "HOLD SHIFT  KEYS"] :theme :light}
   :keys {[:d0 :d1 :d2 :d3 :d4 :d5 :d6 :d7 :d8 :d9] "type a time" :wheel "minutes" :click "start, pause"
          :eq "start, pause" :del "back, stop, clear" [:open :close] "timer, watch, pomo" :shift "hold: key map"}
   :screen :stretch
   :requires #{:display/at-least-128x32} :input #{:raw} :uses #{:sound}}
  :init   init
  :update update-fn
  :view   draw
  :demo   demo
  :subs   subscriptions)
