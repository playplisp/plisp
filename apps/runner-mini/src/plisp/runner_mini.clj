(ns plisp.runner-mini
  "Runner: hop over the cacti for as long as you can. Press any key, or click the wheel, to hop.
  The game gets faster as your score grows. After a crash, press any key to run again.
  Positions are in 1/16 of a pixel and the game steps every 50 ms."
  (:require [plisp.app :refer [defapp]]
            [plisp.game :as g]
            [plisp.view :as v]))

(def sub 16)
(def hop-speed 104)
(def gravity 14)
(def start-speed 32)
(def max-speed 64)
(def sub-per-point 64)
(def runner-x 12)
;; The runner's box, x from (inclusive) and to (exclusive), px: 1 px inside the sprite.
(def box-x0 13)
(def box-x1 21)
(def first-gap 512)

;; ---- art (10x12 runner: run, run, hop, dead; cacti 6x10 and 8x14) -------------------------------

(def runner {:sprite/w 10 :sprite/h 12 :sprite/frames 4 :sprite/bits [14 0 15 0 14 0 24 0 60 0 90 0 153 0 28 0 36 0 66 0 129 0 0 0 14 0 15 0 14 0 24 0 60 0 58 0 88 0 28 0 20 0 36 0 34 0 0 0 14 0 15 0 14 0 25 0 126 0 152 0 24 0 60 0 68 0 66 0 0 0 0 0 21 0 14 0 21 0 24 0 60 0 90 0 153 0 28 0 36 0 66 0 129 0 0 0]})
(def small {:sprite/w 6 :sprite/h 10 :sprite/frames 1 :sprite/bits [48 176 180 180 244 60 48 48 48 48]})
(def large {:sprite/w 8 :sprite/h 14 :sprite/frames 1 :sprite/bits [24 24 152 153 153 153 241 25 31 24 24 24 24 24]})

(defn- cactus-art [kind] (if (= kind :small) small large))

;; ---- rules -------------------------------------------------------------------------------------

(defn ground
  "The ground line's y: h - 12 on a tall screen, h - 4 under 48 px."
  [screen]
  (if (>= (:h screen) 48) (- (:h screen) 12) (- (:h screen) 4)))

(defn speed
  "Scroll speed for a score: 2 px a tick, 1/8 px faster every 50 points, at most 4 px."
  [score]
  (min max-speed (+ start-speed (* 2 (quot score 50)))))

(defn- five [n]
  (cond
    (< n 10) (str "0000" n)
    (< n 100) (str "000" n)
    (< n 1000) (str "00" n)
    (< n 10000) (str "0" n)
    :else (str n)))

;; Both on the left: the shell's battery mark sits on the top right corner.
(defn- hud [score best] [(str (five score) "  HI " (five best)) ""])

(defn new-run
  "A new run, with the runner standing on the ground."
  [{:keys [screen seed best]}]
  {:w (:w screen) :ground (ground screen) :y 0 :vy 0 :dist 0 :speed start-speed
   :score 0 :best best :cacti [] :gap first-gap :seed seed :tick 0 :hud (hud 0 best)})

(defn hop
  "Starts a hop if the runner is on the ground. In the air a hop does nothing."
  [m]
  (if (and (zero? (:y m)) (zero? (:vy m))) (g/sfx (assoc m :vy hop-speed) :hop) m))

(defn touching?
  "True when the runner's box and the cactus's sprite overlap (sub-pixels)."
  [m c]
  (let [art (cactus-art (:kind c))
        x (:x c)]
    (and (< x (* sub box-x1))
         (> (+ x (* sub (:sprite/w art))) (* sub box-x0))
         (< (:y m) (* sub (:sprite/h art))))))

(defn- physics [m]
  (if (or (pos? (:y m)) (pos? (:vy m)))
    (let [y (+ (:y m) (:vy m))]
      (if (<= y 0) (assoc m :y 0 :vy 0) (assoc m :y y :vy (- (:vy m) gravity))))
    m))

(defn- scroll [cacti spd]
  (reduce (fn [out c]
            (let [x (- (:x c) spd)]
              (if (< x 0) out (conj out (assoc c :x x)))))
          []
          cacti))

(defn- spawn [m spd]
  (let [gap (- (:gap m) spd)]
    (if (<= gap 0)
      (let [r1 (plisp.rand/int (:seed m) 2)
            r2 (plisp.rand/int (second r1) 11)]
        (assoc m
               :cacti (conj (:cacti m) {:x (* sub (:w m)) :kind (if (= 0 (first r1)) :small :large)})
               :gap (+ gap (* sub (+ 56 (* 4 (first r2)))))
               :seed (second r2)))
      (assoc m :gap gap))))

(defn tick
  "One 50 ms step: the hop, the moving cacti, the score, a new cactus now and then, and a crash."
  [m]
  (let [m (physics m)
        spd (:speed m)
        dist (+ (:dist m) spd)
        score (quot dist sub-per-point)
        m (assoc m :cacti (scroll (:cacti m) spd) :dist dist :score score :speed (speed score))
        m (spawn m spd)
        m (assoc m :tick (inc (:tick m)) :hud (hud score (max (:best m) score)))
        hit (reduce (fn [acc c] (or acc (touching? m c))) false (:cacti m))]
    (if hit
      (assoc m :state :dead :message ["GAME OVER" (five score)])
      m)))

(defn keys-in
  "While playing: a hop key hops; a let-go does nothing."
  [m in]
  (if (= in :hop) (hop m) m))

(defn input
  "Every key and the wheel click hop. Letting go of a key, or turning the wheel, does nothing,
  so it never starts a run by accident. [:resume] carries on with a paused run."
  [ev]
  (let [tag (first ev)]
    (cond
      (= tag :key) [:hop]
      (= tag :wheel/click) [:hop]
      (= tag :resume) [:a]
      :else [])))

;; How long after a death a key may restart (the hop that came too late must not restart).
(def restart-ms 500)

(def loop-update
  (g/handle {:start new-run :tick tick :keys keys-in :rate 20 :input input}))

(defn- hop-key? [ev]
  (or (= :key (first ev)) (= :wheel/click (first ev))))

(defn update-fn
  "The game loop, with Runner's own rule for a hop key. Before a run it starts the run and
  hops. While paused it carries on. After a crash it starts again, but only after half a second,
  so a hop that came too late does not restart by accident."
  [m ev cx]
  (let [s (:state m)
        now (:now cx)]
    (cond
      (and (= s :paused) (hop-key? ev)) (loop-update m [:resume] cx)
      (and (= s :dead) (hop-key? ev) (< now (+ (get m :dead-at 0) restart-ms))) [m []]
      :else
      (let [r (loop-update m ev cx)
            m2 (first r)
            m2 (cond
                 (and (= s :ready) (hop-key? ev) (= :playing (:state m2))) (hop m2)
                 (and (not= s :dead) (= :dead (:state m2))) (assoc m2 :dead-at now)
                 :else m2)]
        ;; The start hop runs after the loop took its effects, so its sound is taken here.
        [(dissoc m2 :g/fx) (into (second r) (get m2 :g/fx []))]))))

;; ---- drawing -----------------------------------------------------------------------------------

(defn- frame-of [m]
  (cond
    (= :dead (:state m)) 3
    (pos? (:y m)) 2
    :else (mod (quot (:tick m) 4) 2)))

(defn draw
  "Draws the ground, the cacti and the runner. The game adds the score, the best score and
  the messages."
  [m screen]
  (let [w (:w screen)
        gy (ground screen)
        cacti (reduce (fn [out c]
                        (let [art (cactus-art (:kind c))
                              x (quot (:x c) sub)]
                          (if (< x w) (conj out [:sprite art x (- gy (:sprite/h art))]) out)))
                      []
                      (:cacti m))
        ;; at the hop peak on 128x32 the runner may cross the HUD line, so it is drawn where it is
        ry (max 0 (- gy 12 (quot (:y m) sub)))]
    (g/frame screen m
             [[:line 0 gy (v/x screen :right 0 1) gy]]
             cacti
             [[:sprite runner runner-x ry {:frame (frame-of m)}]])))

;; ---- the demo ----------------------------------------------------------------------------------

(defn demo
  "Plays by itself for the preview: it hops just before each cactus, and sometimes looks away."
  [m cx]
  (let [c (first (filter (fn [c] (> (:x c) (* sub box-x1))) (:cacti m)))]
    (if (and c (> (:rand cx) 150) (<= (- (:x c) (* sub box-x1)) (* 5 (:speed m)))) :k/d5 nil)))

(defapp runner-app
  {:id :plisp/runner :screen :stretch :help {:lines ["ANY KEY  HOP" "CLICK  HOP" "HOP OVER THE BLOCKS" "FROM THE GROUND ONLY" "=  START"] :theme :light} :name "Runner" :version 1
   :keys {[:any :click] "hop"} :tap :eq
   :requires #{:display/at-least-128x32} :input #{:raw}}
  :init   (g/init new-run {:title "RUNNER"})
  :update update-fn
  :view   draw
  :demo   demo
  :subs   g/subscriptions)
