(ns plisp.deepdive
  "Deep dive: steer a small submarine through a dark cave, seen from the cockpit. The water is
  black; the walls show only a few cells ahead, and less the deeper you go. Press the sonar and
  a ring of light runs out through the cave: every wall it touches flashes white and glows for a
  moment after, and the treasure it passes shines. Pick up treasure, find an air bubble before
  the air runs out, and take the hatch down to the next cave, which is darker and pays more.
  The 3D view comes from the raycaster in plisp.game (g/raycast); the game itself is plain Clojure.
  Controls: hold 8 to go ahead and 2 to back up, 4 and 6 to turn (or turn the wheel); 5 sends a
  sonar ping. The click starts and pauses."
  (:require [plisp.app :refer [defapp]]
            [plisp.game :as g]
            [plisp.view :as v]))

;; ---- numbers -----------------------------------------------------------------------------------

;; Positions are in 1/256 of a cell, angles in 1/1024 of a turn (g/raycast's units).
(def cell 256)
(def size 20)                  ; the cave is size x size cells
(def speed 22)                 ; 1/256 cells a tick ahead, at 20 ticks a second
(def back-speed 12)
(def turn-rate 18)             ; 1/1024 turn a tick, while 4 or 6 is held
(def wheel-turn 32)            ; a wheel detent
(def hull 60)                  ; the sub's radius against the walls
(def air-full 900)             ; ticks of air: 45 s
(def bubble-air 360)
(def ping-air 10)              ; a ping costs half a second of air
(def ping-speed 80)            ; the ring grows this much a tick: about 6 cells a second
(def ping-life 42)             ; ticks until the glow is gone
(def ping-wait 16)             ; ticks between pings
(def reach 110)                ; pick something up this close

(defn- rnd
  "A quick random number from 0 to bound - 1, and the next seed, as [n seed]."
  [seed bound]
  (let [s (mod (+ (* (mod seed 2147483648) 1103515245) 12345) 2147483648)]
    [(mod (quot s 65536) bound) s]))

;; ---- the cave ----------------------------------------------------------------------------------

(defn- idx [x y] (+ x (* y size)))

(defn- open? [cells x y]
  (and (> x 0) (> y 0) (< x (dec size)) (< y (dec size)) (zero? (nth cells (idx x y)))))

(def dirs [[1 0] [0 1] [-1 0] [0 -1]])

(defn- carve
  "A worm eats the cave out of solid rock from (2, 2): it runs straight, turns now and then and
  opens a small room now and then. Returns [cells end-cell open-cells seed]."
  [seed steps]
  (loop [i 0
         ;; the start, 2x2 open, so the sub is never born in rock
         cells (-> (vec (repeat (* size size) 1)) (assoc (idx 2 2) 0) (assoc (idx 3 2) 0)
                   (assoc (idx 2 3) 0) (assoc (idx 3 3) 0))
         x 2 y 2 d 0 seed seed opened []]
    (if (= i steps)
      [cells [x y] opened seed]
      (let [[t s1] (rnd seed 12)
            d (cond (= t 0) (mod (inc d) 4) (= t 1) (mod (+ d 3) 4) :else d)
            [room s2] (rnd s1 10)
            dv (nth dirs d)
            nx (+ x (first dv))
            ny (+ y (second dv))
            ;; turn back from the edge
            ok (and (> nx 1) (> ny 1) (< nx (- size 3)) (< ny (- size 3)))
            nx (if ok nx x)
            ny (if ok ny y)
            d (if ok d (mod (+ d 1) 4))
            ;; the tunnel is two cells wide; now and then a room opens
            cells (-> cells (assoc (idx nx ny) 0) (assoc (idx (inc nx) ny) 0)
                      (assoc (idx nx (inc ny)) 0) (assoc (idx (inc nx) (inc ny)) 0))
            cells (if (and ok (zero? room))
                    (-> cells (assoc (idx (+ nx 2) ny) 0) (assoc (idx (+ nx 2) (inc ny)) 0)
                        (assoc (idx nx (+ ny 2)) 0) (assoc (idx (inc nx) (+ ny 2)) 0)
                        (assoc (idx (+ nx 2) (+ ny 2)) 0))
                    cells)]
        (recur (inc i) cells nx ny d s2 (if ok (conj opened [nx ny]) opened))))))

(defn- coral
  "About one wall cell in five is a lighter rock (2), by a hash of its place: no random calls."
  [cells seed]
  (let [k (mod seed 97)]
    (loop [i 0 cells cells]
      (if (= i (* size size))
        [cells seed]
        (recur (inc i) (if (and (= 1 (nth cells i)) (zero? (mod (quot (* (+ i k) 2654435761) 65536) 5)))
                         (assoc cells i 2)
                         cells))))))

(defn- centre [c] [(+ 128 (* cell (first c))) (+ 128 (* cell (second c)))])

(defn- scatter
  "n things of a kind and size at open cells picked from the worm's path, past the first few."
  [opened n kind sz seed]
  (let [m (count opened)]
    (loop [i 0 out [] seed seed]
      (if (= i n)
        [out seed]
        (let [[k s] (rnd seed (- m 12))
              p (centre (nth opened (+ 8 k)))]
          (recur (inc i) (conj out [(first p) (second p) kind sz]) s))))))

(defn- run-length
  "Open cells in a row from (x, y) toward direction d."
  [cells x y d]
  (let [dv (nth dirs d)]
    (loop [n 0 x (+ x (first dv)) y (+ y (second dv))]
      (if (open? cells x y) (recur (inc n) (+ x (first dv)) (+ y (second dv))) n))))

(defn- longest-view
  "The angle (0 east, 256 south, ...) of the longest open run from the start cell."
  [cells]
  (loop [d 0 best 0 len -1]
    (if (= d 4)
      (* 256 best)
      (let [n (run-length cells 2 2 d)]
        (if (> n len) (recur (inc d) d n) (recur (inc d) best len))))))

(defn- new-cave
  "The cave for dive `level`: carved, coloured, and stocked with treasure, bubbles and a hatch."
  [m level seed]
  (let [[cells end opened s1] (carve seed (min 250 (+ 170 (* 20 level))))
        [cells s2] (coral cells s1)
        [gems s3] (scatter opened (min 12 (+ 4 level)) :gem 56 s2)
        [bubbles s4] (scatter opened 2 :ball 72 s3)
        hatch (centre end)]
    (assoc m :cave {:w size :h size :cells cells}
           :x (+ 128 (* 2 cell)) :y (+ 128 (* 2 cell)) :angle (longest-view cells)
           :things (conj (into gems bubbles) [(first hatch) (second hatch) :box 120])
           :level level :seed s4 :banner 24)))

;; ---- the model ---------------------------------------------------------------------------------

(defn new-run
  "A new game, at the first dive."
  [{:keys [screen seed best]}]
  (new-cave {:w (:w screen) :h (:h screen) :best best :hud :none :g/invert true
             :score 0 :air air-full :ping nil :wait 0
             :fwd false :back false :tl false :tr false}
            1 seed))

(defn- blocked? [cells x y]
  (let [a (fn [px py] (not (open? cells (quot px cell) (quot py cell))))]
    (or (a (- x hull) (- y hull)) (a (+ x hull) (- y hull))
        (a (- x hull) (+ y hull)) (a (+ x hull) (+ y hull)))))

(defn- move
  "Ahead (or back) by `v`, one axis at a time, so the sub slides along a wall."
  [m v]
  (if (zero? v)
    m
    (let [cells (:cells (:cave m))
          a (:angle m)
          dx (quot (* v (g/cos a)) 256)
          dy (quot (* v (g/sin a)) 256)
          nx (+ (:x m) dx)
          m (if (blocked? cells nx (:y m)) m (assoc m :x nx))
          ny (+ (:y m) dy)]
      (if (blocked? cells (:x m) ny) m (assoc m :y ny)))))

(defn- near? [m t]
  (and (< (abs (- (first t) (:x m))) reach) (< (abs (- (second t) (:y m))) reach)))

(defn- pick-up
  "Things the sub touches: treasure scores, a bubble refills the air, the hatch dives deeper."
  [m]
  (let [ts (:things m)
        hit (first (filter (fn [t] (near? m t)) ts))]
    (if (nil? hit)
      m
      (let [kind (nth hit 2)
            ;; take away this one thing only (two can share a cell)
            k (loop [k 0] (if (= (nth ts k) hit) k (recur (inc k))))
            m (assoc m :things (into (subvec ts 0 k) (subvec ts (inc k))))]
        (cond
          (= kind :gem) (g/sfx (assoc m :score (+ (:score m) (* 10 (:level m))) :flash 3) :pick)
          (= kind :ball) (g/sfx (assoc m :air (min air-full (+ (:air m) bubble-air)) :flash 3) :chirp)
          :else (new-cave (assoc (g/sfx m :level) :air (min air-full (+ (:air m) 300))
                                 :score (+ (:score m) (* 25 (:level m))))
                          (inc (:level m)) (:seed m)))))))

(defn tick
  "One 50 ms step: turn, move, the sonar ping, the air running down, and picking things up."
  [m]
  (let [turn (- (if (:tr m) turn-rate 0) (if (:tl m) turn-rate 0))
        v (- (if (:fwd m) speed 0) (if (:back m) back-speed 0))
        m (move (assoc m :angle (mod (+ (:angle m) turn) 1024)) v)
        p (:ping m)
        m (assoc m :ping (if (and p (< p ping-life)) (inc p) nil)
                 :wait (max 0 (dec (:wait m)))
                 :air (dec (:air m))
                 :banner (max 0 (dec (:banner m)))
                 :flash (max 0 (dec (get m :flash 0))))
        m (pick-up m)]
    (if (<= (:air m) 0)
      (assoc m :state :dead :message ["OUT OF AIR" (str "TREASURE " (:score m))])
      m)))

(defn- ping [m]
  (if (pos? (:wait m))
    m
    (g/sfx (assoc m :ping 0 :wait ping-wait :air (- (:air m) ping-air)) :ping)))

(def held {:k/d8 :fwd :k/d2 :back :k/d4 :tl :k/d6 :tr})

(defn keys-in
  "A held key moves or turns the sub until you let it go."
  [m in]
  (cond
    (= in :release) (assoc m :fwd false :back false :tl false :tr false)
    (= in :ping) (ping m)
    (= in :wheel-left) (assoc m :angle (mod (- (:angle m) wheel-turn) 1024))
    (= in :wheel-right) (assoc m :angle (mod (+ (:angle m) wheel-turn) 1024))
    (contains? #{:fwd :back :tl :tr} in) (assoc m in true)
    :else m))

(defn- input
  "Raw keys to inputs: a held key, 5 (or SPC) the ping, the wheel turns, a click is :a."
  [ev]
  (let [tag (first ev)
        k (second ev)]
    (cond
      (= tag :key) (cond
                     (get held k) [(get held k)]
                     (or (= k :k/d5) (= k :k/spc)) [:ping]
                     (= k :k/eq) [:a]
                     :else [])
      (= tag :wheel/turn) (vec (repeat (abs k) (if (pos? k) :wheel-left :wheel-right)))
      (= tag :wheel/click) [:a]
      :else [])))

(def handle (g/handle {:start new-run :tick tick :keys keys-in :rate 20 :input input}))

(defn update-fn
  "Letting go of a key stops only what that key did, so 8 held through a turn keeps going. A
  release goes straight to the model: g/handle would read it as a restart after a crash."
  [m ev cx]
  (if (= (first ev) :key/up)
    (let [h (get held (second ev))
          ;; g/handle keeps the keys that are down here, and never sees this one come up
          m (assoc m :g/held [])]
      [(if (and h (= :playing (:state m))) (assoc m h false) m) []])
    (handle m ev cx)))

;; ---- drawing -----------------------------------------------------------------------------------

(def white {:ink :white})
(def tiny {:font :tiny})
(def tiny-right {:font :tiny :align :right})
(def centred {:align :center})

(defn- light-of
  "Near walls are lit 9 on the first dive, a level less for each dive deeper (at least 5)."
  [m]
  (max 5 (- 10 (:level m))))

(def shade-steps 48)            ; the shade table: 48 quarter cells, 12 cells deep

(def lamps
  "The sub's own lamp in the shade table, for each light-of from 5 to 9: made once, not each frame."
  (mapv (fn [near] (mapv (fn [i] (- near (quot (* 5 i) 4))) (range shade-steps))) (range 5 10)))

(def unpinged
  "The shade tables with no sonar ring: the lamps, never below 0."
  (mapv (fn [lamp] (mapv (fn [l] (max 0 l)) lamp)) lamps))

(defn- shade
  "The light at each quarter cell of distance, for g/raycast's :shade: the sub's own lamp,
  dimmer far away and deeper down, and the sonar ring. The ring's front is a band of full light
  for the first half of its life, then fading; behind the front the water glows for a few cells,
  a glow that shortens as the ring fades."
  [m]
  (let [k (- (light-of m) 5)
        p (:ping m)]
    (if (nil? p)
      (get unpinged k)
      (let [lamp (get lamps k)
            r (* p ping-speed)
            peak (min 16 (quot (* 32 (- ping-life p)) ping-life))
            tail (+ 2 (quot p 6))]
        (loop [i 0 out []]
          (if (= i shade-steps)
            out
            (let [d (* i 64)
                  ring (cond
                         (< (abs (- d r)) 120) peak
                         (< d r) (- peak (quot (* (- r d) tail) 256))
                         :else 0)]
              (recur (inc i) (conj out (max (get lamp i) ring))))))))))

(defn- hud
  "The strip at the top: the air bar, the dive and the treasure at the right edge (plisp.view)."
  [m scr]
  (let [air (quot (* 40 (max 0 (:air m))) air-full)]
    [[:fill 0 0 (:w scr) 7 white]
     [:rect 0 1 42 5]
     [:fill 1 2 air 3]
     [:text 45 1 (str "D" (:level m)) tiny]
     [:text (v/x scr :right 0 1) 1 (str (:score m)) tiny-right]]))

(defn draw
  "Draws the cockpit view, the air bar, the dive number and the treasure. It draws dark on
  light, and the game turns it around, so the cave is lit on black."
  [m screen]
  (let [w (:w screen)
        h (:h screen)
        h1 (- h 11)
        view (g/raycast {:x (:x m) :y (:y m) :angle (:angle m)} (:cave m)
                        {:view [0 7 w (- h 7)] :shade (shade m) :floor 2 :planes 4
                         :things (:things m) :boost 2})]
    (g/frame screen m
             view
             (hud m screen)
             (if (pos? (get m :flash 0)) [[:invert 0 7 w (- h 7)]] [])
             (if (and (pos? (:banner m)) (= :playing (:state m)))
               [[:fill 0 h1 w 11 white] [:text (v/x screen :center 0) (inc h1) (str "DIVE " (:level m)) centred]]
               []))))

;; ---- the demo ----------------------------------------------------------------------------------

(defn- clear?
  "Can the sub go `dist` straight ahead, toward (c, s) (256 is 1), from where it is?"
  [m c s dist]
  (let [cells (:cells (:cave m))]
    (loop [d 48]
      (cond
        (> d dist) true
        (blocked? cells (+ (:x m) (quot (* c d) 256)) (+ (:y m) (quot (* s d) 256))) false
        :else (recur (+ d 48))))))

(defn- in-sight
  "The nearest thing within 5 cells that the sub can reach in a straight line, as
  [distance dx dy], or nil. The distance is the longer side plus half the shorter."
  [m]
  (reduce (fn [best t]
            (let [dx (- (first t) (:x m))
                  dy (- (second t) (:y m))
                  ax (abs dx)
                  ay (abs dy)
                  d (max 1 (+ (max ax ay) (quot (min ax ay) 2)))]
              (if (and (< d 1280) (or (nil? best) (< d (first best)))
                       (clear? m (quot (* 256 dx) d) (quot (* 256 dy) d) (- d reach)))
                [d dx dy]
                best)))
          nil
          (:things m)))

(defn- turn-key
  "The key to turn with: the way the sub turns already, else the more open side."
  [m a]
  (let [open (fn [a] (clear? m (g/cos a) (g/sin a) 256))]
    (cond
      (:tl m) :k/d4
      (:tr m) :k/d6
      (open (+ a 256)) :k/d6
      :else :k/d4)))

(defn demo
  "Plays by itself for the preview: a ping now and then; a turn toward treasure, air or the hatch in plain sight, and
  ahead once it is in front; else ahead along the cave, with a turn at a wall. It does not plan a
  way to the hatch, so the air runs out sooner or later."
  [m cx]
  (let [a (:angle m)
        c (g/cos a)
        s (g/sin a)
        r (:rand cx)
        t (in-sight m)]
    (cond
      (and (nil? (:ping m)) (zero? (:wait m)) (< r 120)) :k/d5
      t (let [dx (nth t 1)
              dy (nth t 2)
              ahead (+ (* c dx) (* s dy))
              across (- (* c dy) (* s dx))]
          (cond
            (< (* 5 (abs across)) ahead) :k/d8
            (neg? across) :k/d4
            :else :k/d6))
      (not (clear? m c s 144)) (turn-key m a)
      (and (or (:tl m) (:tr m)) (not (clear? m c s 384)) (< r 700)) (turn-key m a)
      (> r 980) (if (even? r) :k/d4 :k/d6)
      :else :k/d8)))

(defapp deepdive
  {:id :plisp/deepdive :help {:lines ["8 2  AHEAD, BACK" "4 6  TURN, OR WHEEL" "5  SONAR PING" "FIND AIR AND HATCH" "CLICK  START, PAUSE"] :theme :dark} :name "Deep dive" :screen :stretch :version 1
   :keys {[:d8 :d2] "ahead, back" [:d4 :d6 :wheel] "turn" [:d5 :spc] "sonar ping" [:click :eq] "start, pause"}
   :requires #{:display/at-least-128x32} :input #{:raw}}
  :init   (g/init new-run {:title "DEEP DIVE"})
  :update update-fn
  :view   draw
  :demo   demo
  :subs   g/subscriptions)
