(ns plisp.slipstream
  "Slipstream: fly a small ship, two triangles for wings, low over an endless field of blocks, and
  do not touch one. At the end of each stage the blocks line up into two walls that squeeze you to
  the middle and then open again, like the neck of an hourglass; past the neck the next stage is
  faster and the field denser. The view banks a little as you steer. Pseudo-3D with a small
  camera (`plisp.slipstream.view3d`): every block is a solid box in perspective.
  Controls: hold a key on the left half of the keypad to steer left, on the right half to steer
  right (let go and the ship glides straight); each wheel detent nudges the ship (toward the top
  is left). The click starts and pauses. Its own small loop and frame, not the shared game
  library: with the library loaded it did not fit the device heap."
  (:require [plisp.app :refer [defapp]]
            [plisp.slipstream.world :as w]
            [plisp.slipstream.view :refer [draw]]))

(def theme
  "tempo=128 step=16 loop
pulse1: duty=25 vol=9 decay=5
E5 _ _ A5 _ _ C6 _ B5 _ A5 _ G5 _ E5 _
F5 _ _ A5 _ _ C6 _ A5 _ G5 _ F5 _ C5 _
D5 _ _ G5 _ _ B5 _ A5 _ G5 _ D5 _ B4 _
E5 _ G5 _ B5 _ E6 _ D6 _ B5 _ G5 _ E5 _
A5 _ C6 A5 _ E5 A5 _ C6 _ D6 _ E6 _ C6 _
A5 _ C6 A5 _ F5 A5 _ C6 _ E6 _ D6 _ C6 _
B5 _ D6 B5 _ G5 B5 _ D6 _ G6 _ F6 _ D6 _
E6 _ _ D6 _ _ B5 _ G#5 _ B5 _ D6 _ B5 _
pulse2: duty=50 vol=8 decay=2
A3 - A3 A3 A4 - A3 - A3 - A3 A3 A4 - G3 -
F3 - F3 F3 F4 - F3 - F3 - F3 F3 F4 - F3 -
G3 - G3 G3 G4 - G3 - G3 - G3 G3 G4 - G3 -
E3 - E3 E3 E4 - E3 - E3 - E3 E3 E4 - G3 -
A3 - A3 A3 A4 - A3 - A3 - A3 A3 A4 - G3 -
F3 - F3 F3 F4 - F3 - F3 - F3 F3 F4 - F3 -
G3 - G3 G3 G4 - G3 - G3 - G3 G3 G4 - G3 -
E3 - E3 E3 E4 - E3 - E3 - E3 E3 E4 - E3 -
noise: K - H - S - H K K - H - S - H O")

;; ---- the model ---------------------------------------------------------------------------------

;; (new-run screen seed state) -> a run at stage 1 in `state`, the field ahead already made.
(defn new-run
  [screen seed state]
  (w/spawn {:w (:w screen) :h (:h screen) :seed seed :state state :flash 0 :x 0 :vx 0 :z 0
            :speed w/start-speed :roll 0 :blocks [] :next 160 :mode :field
            :rows-left w/stage-rows :level 1 :banner 30 :score 0}))

;; (steer-dir m) -> -1 left, 1 right, 0 straight. With keys held on both sides the side pressed
;; last wins (holding right and tapping left steers left, not straight). With no key held, a tap
;; since the last tick (:tap) still steers for that one tick, so a press and let-go between two
;; frames is never lost, even with quick taps.
(defn steer-dir [m]
  (let [l (:l m) r (:r m) side (if (and l r) (:last m) (cond l :left r :right :else (:tap m)))]
    (cond (= side :left) -1 (= side :right) 1 :else 0)))

;; (tick m) -> one 50 ms step: steer (the sideways speed moves 1 a tick toward the held side's
;; top speed, or back to 0), fly ahead, bank the view into the turn, make and drop rows, end the
;; stage past the neck, and crash on a block.
(defn tick
  [m]
  (let [vm (w/vmax m)
        target (* vm (steer-dir m))
        vx (+ (:vx m) (max -1 (min 1 (- target (:vx m)))))
        z (+ (:z m) (:speed m))
        roll (+ (:roll m) (quot (- (- (quot (* w/max-roll vx) vm)) (:roll m)) 3))
        m (w/cull (w/spawn (assoc m :tap nil :vx vx :x (+ (:x m) vx) :z z :roll roll :score (quot z 16)
                                  :banner (max 0 (dec (:banner m))))))
        m (if (and (:stage-z m) (>= (+ z w/ship-ahead) (:stage-z m)))
            (assoc m :stage-z nil :level (inc (:level m)) :banner 30
                   :speed (min w/max-speed (inc (:speed m))))
            m)]
    (if (w/hit? m)
      (assoc m :state :dead :message ["CRASH" (str "DISTANCE " (:score m))])
      m)))

;; The keypad's left and right halves. The middle column of the 5-key rows (9 6 3 SPC) is in
;; neither; the top row has six keys over the same width, three a side.
(def side-of
  {:k/shift :left :k/c :left :k/del :left :k/mr :right :k/mplus :right :k/sqrt :right
   :k/d7 :left :k/d8 :left :k/open :right :k/close :right
   :k/d4 :left :k/d5 :left :k/mul :right :k/div :right
   :k/d1 :left :k/d2 :left :k/add :right :k/sub :right
   :k/d0 :left :k/dot :left :k/ans :right :k/eq :right})

;; (held-sides m) -> m with :l and :r true while any held key is on that side.
(defn- held-sides [m]
  (let [sides (set (map side-of (:held m)))]
    (assoc m :l (contains? sides :left) :r (contains? sides :right))))

;; (steer m input) -> a held key on a side steers that way until every key on that side is let
;; go: the run keeps the set of held keys (:held), so rolling taps on one side, or letting go of
;; one key while another is down, never drop the steering. A wheel detent nudges the sideways
;; speed (it eases back when no key is held). A pause sends :release, which lets go of every key.
(defn steer
  [m in]
  (cond
    (vector? in) (held-sides (if (= :down (first in))
                               (assoc m :held (conj (get m :held #{}) (second in))
                                      :last (side-of (second in)) :tap (side-of (second in)))
                               (assoc m :held (disj (get m :held #{}) (second in)))))
    (= in :release) (assoc m :held #{} :l false :r false :tap nil)
    (= in :wheel-left) (assoc m :vx (max (- (w/vmax m)) (- (:vx m) w/nudge)))
    (= in :wheel-right) (assoc m :vx (min (w/vmax m) (+ (:vx m) w/nudge)))
    :else m))

;; ---- the loop: ready, playing, paused, dead ------------------------------------------------------

(defn inputs
  "An event as inputs: a key on a side is [:down k], letting go of it [:up k]; a
  middle-column key gives nothing either way. Each wheel detent is :wheel-left (toward the top)
  or :wheel-right; a click is :a."
  [ev]
  (let [tag (first ev)
        s (get side-of (second ev))]
    (cond
      (= tag :key) (if s [[:down (second ev)]] [])
      (= tag :key/up) (if s [[:up (second ev)]] [])
      (= tag :wheel/turn) (let [n (second ev)]
                            (vec (repeat (abs n) (if (pos? n) :wheel-left :wheel-right))))
      (= tag :wheel/click) [:a]
      :else [])))

(defn- seed-of [cx]
  (+ 1 (mod (* (+ (:now cx) 7) 2654435761) 4294967295)))

(defn init [cx]
  [(new-run (:screen cx) (seed-of cx) :ready) []])

;; One input. Playing: the click pauses (and lets go of the keys), the rest steer. A let-go never
;; starts anything. Dead: after the flash, any press flies again. Ready or paused: any press flies.
(defn- press
  [m in cx]
  (let [s (:state m)]
    (cond
      (= s :playing) (if (= in :a) (steer (assoc m :state :paused) :release) (steer m in))
      (or (= in :release) (and (vector? in) (= :up (first in)))) m
      (= s :dead) (if (pos? (:flash m)) m (new-run m (seed-of cx) :playing))
      :else (assoc m :state :playing))))

;; Frames come at 20 a second while playing or flashing: one tick each. A crash flashes 4 frames.
(defn step
  [m ev cx]
  (let [tag (first ev)
        s (:state m)
        m2
     (cond
       (= tag :frame) (cond
                        (= s :playing) (let [m2 (tick m)]
                                         (if (= :dead (:state m2)) (assoc m2 :flash 4) m2))
                        (pos? (:flash m)) (assoc m :flash (dec (:flash m)))
                        :else m)
       (= tag :app/resume) (if (= s :playing) (steer (assoc m :state :paused) :release) m)
       :else (reduce (fn [m in] (press m in cx)) m (inputs ev)))]
    ;; The music plays while the ship flies: a pause or a crash stops it.
    [m2 (cond
          (and (= :playing (:state m2)) (not= :playing s)) [[:chip/song theme]]
          (not= :playing s) []
          (= :dead (:state m2)) [[:chip/off] [:sfx :crash]]
          (= :paused (:state m2)) [[:chip/off]]
          (> (:level m2) (:level m)) [[:sfx :level]]
          :else [])]))

(defn subscriptions [m]
  (if (or (= :playing (:state m)) (pos? (:flash m))) {:frames 20} {}))

;; ---- the demo ----------------------------------------------------------------------------------

;; How far ahead the way at `x` is free of `blocks`.
(defn- clear [blocks sz x]
  (reduce (fn [far b]
            (let [d (- (second b) sz)]
              (if (and (> d -8) (< (abs (- (first b) x)) 20)) (min far d) far)))
          240 blocks))

;; The demo: away from a block ahead, to the side that stays free longer; to the middle of a neck.
(defn demo [m cx]
  (let [bs (:blocks (:late cx))
        x (:x m)
        sz (+ (:z m) w/ship-ahead)
        side (fn [s] (max (clear bs sz (+ x (* s 24))) (clear bs sz (+ x (* s 48)))))
        off (if (= :funnel (:mode m)) (- x (:fc m)) 0)]
    (cond
      (< (clear bs sz x) 110) (if (> (side -1) (side 1)) :k/d4 :k/mul)
      (> off 6) :k/d4
      (< off -6) :k/mul
      :else nil)))

(defapp slipstream
  {:id :plisp/slipstream :screen :stretch :help {:lines ["LEFT KEYS  STEER L" "RIGHT KEYS  STEER R" "WHEEL  NUDGE" "MISS THE BLOCKS" "CLICK  START, PAUSE"] :theme :dark} :name "Slipstream" :version 1
   :keys {:left-half "left" :right-half "right" :wheel "nudge" :click "start, pause"}
   :requires #{:display/at-least-128x32} :input #{:raw}}
  :init   init
  :update step
  :view   draw
  :demo   demo
  :subs   subscriptions)
