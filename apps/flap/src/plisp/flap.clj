(ns plisp.flap
  "Flap: tap any key, or turn the wheel, to flap. Fly through the gaps in the pipes; each pipe
  you pass is a point."
  (:require [plisp.app :refer [defapp]]
            [plisp.game :as g :refer [defsprite]]))

(defsprite bird
  [".XX.."   ; rising
   "XXXXX"
   "XXX.X"
   ".XXX."]
  [".XX.."   ; falling
   "XXXXX"
   "XXXXX"
   "X..X."])

;; Positions in 1/16 pixel, so falling speeds up smoothly with whole numbers.
(def sub 16)
(def gravity 4)
;; How hard a flap is and how tall a gap is, by the screen: on 128 x 32 a tall-screen flap hits the
;; ceiling. Tuned by automatic tests that play the game.
(def flap-speed -36)
(def short-flap -24)
(def pipe-gap 24)
(def short-gap 20)
(def max-fall 40)
(def bird-x 24)
(def bird-w 5)
(def bird-h 4)
(def pipe-w 8)
(def pipe-every 52)
(def speed 20)

(defn- short? [ar] (< (:h ar) 40))
(defn- gap-of [ar] (if (short? ar) short-gap pipe-gap))
;; The least pipe above and below a gap. On 128 x 32 it is 1 px, so the gaps can move.
(defn- edge-of [ar] (if (short? ar) 1 4))

(defn- gap-top
  "A random top for a pipe's gap inside the arena, and the seed after."
  [ar seed]
  (let [room (max 1 (- (:h ar) (gap-of ar) (* 2 (edge-of ar))))
        r (plisp.rand/int seed room)]
    [(+ (:y ar) (edge-of ar) (first r)) (second r)]))

(defn- add-pipe [m x]
  (let [r (gap-top (:arena m) (:seed m))]
    (-> m
        (update :pipes conj {:x (* sub x) :gap (first r) :passed false})
        (assoc :seed (second r)))))

(defn new-game
  "A new game: the bird in the middle, and pipes coming from the right."
  [{:keys [screen seed best]}]
  (let [ar (g/arena screen)
        m {:arena ar :seed seed :best best :score 0 :tick 0
           :y (* sub (+ (:y ar) (quot (:h ar) 2))) :vy 0 :pipes []}
        ;; enough pipes to cover the screen, so each new one comes in past the right edge
        n (inc (quot (+ (:w ar) 10 pipe-w) pipe-every))]
    (reduce (fn [m i] (add-pipe m (+ (:w ar) 10 (* i pipe-every)))) m (range n))))

(defn flap
  "Any key press or wheel detent flaps. Letting go of a key does nothing."
  [m input]
  (if (= input :release) m (g/sfx (assoc m :vy (if (short? (:arena m)) short-flap flap-speed)) :flap)))

(defn input
  "Every key and every wheel detent is a flap; the wheel's click starts and pauses."
  [ev]
  (let [tag (first ev)]
    (cond
      (= tag :key) [:flap]
      (= tag :key/up) [:release]
      (= tag :wheel/turn) [:flap]
      (= tag :wheel/click) [:a]
      :else [])))

(defn- hits? [m p]
  (let [bx bird-x
        by (quot (:y m) sub)
        px (quot (:x p) sub)]
    (and (< bx (+ px pipe-w))
         (> (+ bx bird-w) px)
         (or (< by (:gap p)) (> (+ by bird-h) (+ (:gap p) (gap-of (:arena m))))))))

(defn tick
  "One step: gravity pulls the bird down, the pipes move left, a new pipe comes, and the score counts."
  [m]
  (let [ar (:arena m)
        vy (min max-fall (+ (:vy m) gravity))
        y (+ (:y m) vy)
        pipes (map (fn [p] (update p :x - speed)) (:pipes m))
        passed (count (filter (fn [p] (and (not (:passed p)) (< (+ (quot (:x p) sub) pipe-w) bird-x)))
                              pipes))
        pipes (vec (map (fn [p] (if (< (+ (quot (:x p) sub) pipe-w) bird-x) (assoc p :passed true) p))
                        pipes))
        gone (filter (fn [p] (< (quot (:x p) sub) (- pipe-w))) pipes)
        m (assoc m :vy vy :y y :tick (inc (:tick m))
                 :pipes (vec (filter (fn [p] (>= (quot (:x p) sub) (- pipe-w))) pipes))
                 :score (+ (:score m) passed))
        m (if (seq gone)
            (add-pipe m (+ (quot (:x (last (:pipes m))) sub) pipe-every))
            m)
        top (* sub (:y ar))
        bottom (* sub (- (+ (:y ar) (:h ar)) bird-h))]
    (if (or (< (:y m) top) (> (:y m) bottom) (some (fn [p] (hits? m p)) (:pipes m)))
      (g/sfx (assoc m :state :dead) :crash)
      (if (pos? passed) (g/sfx m :point) m))))

(defn draw
  "Draws the pipes, the ground and the bird, with its wings up while it rises."
  [m screen]
  (let [ar (:arena m)
        bottom (+ (:y ar) (:h ar))
        pipes (reduce into []
                      (map (fn [p]
                             (let [x (quot (:x p) sub)]
                               [[:fill x (:y ar) pipe-w (- (:gap p) (:y ar))]
                                [:fill x (+ (:gap p) (gap-of (:arena m))) pipe-w
                                 (- bottom (+ (:gap p) (gap-of (:arena m))))]]))
                           (:pipes m)))]
    (g/frame screen m
             pipes
             [[:sprite bird bird-x (quot (:y m) sub) {:frame (if (neg? (:vy m)) 0 1)}]])))

;; ---- the demo ----------------------------------------------------------------------------------

(defn demo
  "Plays by itself for the preview: it flaps when the bird nears the bottom of the next gap,
  a little early or late, and sometimes not at all."
  [m cx]
  (let [ar (:arena m)
        p (first (filter (fn [p] (>= (+ (quot (:x p) sub) pipe-w) bird-x)) (:pipes m)))
        low (if p (+ (:gap p) (gap-of ar)) (+ (:y ar) (quot (:h ar) 2)))
        soon (+ bird-h (quot (+ (:y m) (* 3 (:vy m))) sub))]
    (cond
      (< (:rand cx) 250) nil          ; looks away
      (> (:rand cx) 985) :k/d5        ; flaps for nothing
      (and (pos? (:vy m)) (> soon (+ (- low 5) (quot (:rand cx) 250)))) :k/d5
      :else nil)))

(defapp flap-app
  {:id :plisp/flap :screen :stretch :help {:lines ["ANY KEY  FLAP" "WHEEL  FLAP" "FLY THROUGH THE GAPS" "A PIPE IS A POINT" "CLICK  START, PAUSE"] :theme :light} :name "Flap" :version 1
   :keys {[:any :wheel] "flap" :click "start, pause"} :tap :eq
   :requires #{:display/at-least-128x32} :input #{:raw}}
  :init   (g/init new-game {:title "FLAP"})
  :update (g/handle {:start new-game :tick tick :keys flap :rate 30 :input input})
  :view   draw
  :demo   demo
  :subs   g/subscriptions)
