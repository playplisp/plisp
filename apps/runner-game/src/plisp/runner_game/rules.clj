(ns plisp.runner-game.rules
  "Runner's model and every transition (CRT1-T5). Contract: apps/runner-game/CONTRACT.md §2, §4.
  Design: docs/workstreams/WS-AP/runner-design.md. Fixed-point integers only (1/16 px, 50 ms
  ticks); time is the `now` argument; randomness is `:seed`.
  CRT1-T0 stub: the constants are contract data; the functions are CRT1-T5's."
  (:require [plisp.hash :as hash]
            [plisp.rand :as rand]))

(def sub "Sub-pixels per pixel." 16)
(def tick-ms "One tick." 50)
(def hop-speed "Vertical speed at the start of a hop, sub/tick." 96)
(def gravity "Speed lost per tick, sub/tick." 16)
(def start-speed "Scroll speed at score 0, sub/tick." 32)
(def speed-step "Scroll speed added every `points-per-step` points." 2)
(def points-per-step 50)
(def max-speed "Scroll speed, at most, sub/tick." 64)
(def sub-per-point "Distance per point, sub-pixels (4 px)." 64)
(def runner-x "The runner sprite's left edge, px." 12)
(def hitbox "The runner's box, x from (inclusive) and to (exclusive), px." [13 21])
(def first-gap "The gap before a run's first cactus, sub-pixels (32 px)." 512)
(def restart-ms "A key restarts only this long after the death." 500)
(def max-catch-up "Ticks one [:frame] may run, at most." 2)
(def cactus-size "Cactus kind -> [w h] px. (ASK-0046: two sizes)" {:small [6 10] :large [8 14]})

(defn ground
  "(ground screen) -> the ground line's y: (- h 12) when h >= 48, else (- h 4). (ASK-0046)"
  [{:keys [h]}]
  (if (>= h 48) (- h 12) (- h 4)))

(defn speed
  "(speed score) -> (min max-speed (+ start-speed (* speed-step (quot score points-per-step))))."
  [score]
  (min max-speed (+ start-speed (* speed-step (quot score points-per-step)))))

(defn digest->seed
  "(digest->seed d) -> the first 4 bytes of `d`, big-endian (runner CONTRACT §11.1)."
  [d]
  (reduce (fn [acc b] (+ (* acc 256) b)) 0 (take 4 d)))

(defn new-run
  "(new-run screen best seed state) -> a model with no distance, no cacti, the runner on the
  ground, `:gap` first-gap, in `state` (:ready at init, :running for a restart) (§2, §4.1)."
  [screen best seed state]
  {:state state :w (:w screen) :ground (ground screen) :y 0 :vy 0 :dist 0 :speed start-speed
   :score 0 :best best :cacti [] :gap first-gap :seed seed :tick 0 :next-tick-at nil
   :dead-at nil})

(defn hop
  "(hop m) -> m with :vy hop-speed when the runner is on the ground (:y 0 and :vy 0), else m."
  [m]
  (if (and (zero? (:y m)) (zero? (:vy m))) (assoc m :vy hop-speed) m))

(defn touching?
  "(touching? m cactus) -> true when the runner's box and the cactus's box overlap (§4.4)."
  [m {:keys [x kind]}]
  (let [[cw ch] (cactus-size kind)
        [x0 x1] hitbox]
    (and (< x (* sub x1))
         (> (+ x (* sub cw)) (* sub x0))
         (< (:y m) (* sub ch)))))

(defn- physics [{:keys [y vy] :as m}]
  (if (or (> y 0) (> vy 0))
    (let [y' (+ y vy) vy' (- vy gravity)]
      (if (<= y' 0) (assoc m :y 0 :vy 0) (assoc m :y y' :vy vy')))
    m))

(defn- spawn [m spd]
  (let [gap (- (:gap m) spd)]
    (if (<= gap 0)
      (let [[k s1] (rand/int (:seed m) 2)
            [g s2] (rand/int s1 11)]
        (assoc m
               :cacti (conj (:cacti m) {:x (* sub (:w m)) :kind (if (= k 0) :small :large)})
               :gap (+ gap (* sub (+ 56 (* 4 g))))
               :seed s2))
      (assoc m :gap gap))))

(defn tick
  "(tick m) -> [m' happened]: one 50 ms tick, in the order of §4.3. happened is nil or :die."
  [m]
  (let [m (physics m)
        spd (:speed m)
        m (assoc m :cacti (vec (remove #(< (:x %) 0) (map #(update % :x - spd) (:cacti m)))))
        dist (+ (:dist m) spd)
        score (quot dist sub-per-point)
        m (spawn (assoc m :dist dist :score score :speed (speed score)) spd)
        m (update m :tick inc)]
    (if (some #(touching? m %) (:cacti m))
      [(assoc m :state :dead :next-tick-at nil :best (max (:best m) score)) :die]
      [m nil])))

(defn advance
  "(advance m now) -> [m' happened]: what one [:frame] at `now` does while :running: up to
  `max-catch-up` ticks that are due (§4.2). happened is the vector of the ticks' non-nil results."
  [m now]
  (let [[m happened]
        (loop [m m, n 0, happened []]
          (if (or (>= n max-catch-up) (not= :running (:state m)) (< now (:next-tick-at m)))
            [m happened]
            (let [[m' h] (tick m)
                  m' (if (= :running (:state m')) (update m' :next-tick-at + tick-ms) m')
                  m' (if h (assoc m' :dead-at now) m')]
              (recur m' (inc n) (cond-> happened h (conj h))))))]
    [(if (and (= :running (:state m)) (>= now (:next-tick-at m)))
       (assoc m :next-tick-at (+ now tick-ms))
       m)
     happened]))

(defn subscriptions
  "(subscriptions m) -> {:frames 20} while :running, else {:frames 0}."
  [m]
  {:frames (if (= :running (:state m)) 20 0)})
