(ns plisp.slipstream.world
  "Slipstream's world: the block field, the hourglass at the end of each stage, and hits. A
  block is [x z d]: its centre x and z, and half its depth. A file of its own so the loader reads
  Slipstream in parts that each fit the device heap.")

;; World units (see view3d): a block is 16 wide and 16 tall; the camera flies 20 above the ground.
(def half 8)                  ; half a block
(def cam-h 20)
(def far 256)                 ; blocks appear this far ahead of the camera
(def ship-ahead 38)           ; the ship flies this far ahead of the camera (it is drawn there)
(def ship-half 5)             ; half the ship's width, for hits
(def field-gap 32)            ; the field's rows are this far apart
(def band 260)                ; a field row's blocks fall within this of the ship
(def stage-rows 36)           ; field rows in stage 1; each stage adds 6
(def start-speed 6)           ; world units a tick, 20 ticks a second
(def max-speed 12)
(def nudge 3)                 ; a wheel detent adds this much sideways speed
(def max-roll 110)            ; the view's bank at full steer (v/camera :roll, about 6 degrees)

;; The hourglass: walls of blocks, one a side a row. A wall block is twice as deep as a field
;; block (32), and its rows are 32 apart, so each wall is solid at half the blocks to draw. The
;; walls start `mouth` from the middle, close 24 a row (the ship can keep up: it steers 5 a tick
;; for each 6 ahead, about 27 a row), hold `neck` for a few rows, then open 64 a row.
(def wall-half 16)
(def wall-gap 32)
(def mouth 262)               ; neck + 10 close steps: the last step is no bigger
(def neck 22)
(def close-step 24)
(def open-step 64)
(def neck-rows 3)
(def close-rows (quot (- mouth neck) close-step))
(def open-rows (quot (- mouth neck) open-step))
(def funnel-rows (+ close-rows neck-rows open-rows))

(defn vmax [m] (quot (* 5 (:speed m)) 6))

;; (rnd seed bound) -> [n seed']: n in 0 .. bound - 1, from a 31-bit linear congruential
;; generator. A few eval steps a call, where plisp.rand/int costs about a thousand.
(defn rnd
  [seed bound]
  (let [s (mod (+ (* (mod seed 2147483648) 1103515245) 12345) 2147483648)]
    [(mod (quot s 65536) bound) s]))

;; The hourglass's half-width at its row i.
(defn gap-at
  [i]
  (cond
    (< i close-rows) (- mouth (* i close-step))
    (< i (+ close-rows neck-rows)) neck
    :else (+ neck (* (- i close-rows neck-rows -1) open-step))))

;; A row of the field at (:next m): a few blocks scattered across the band around the ship.
(defn field-row
  [m]
  (let [n (min 4 (+ 2 (quot (:level m) 2)))
        z (:next m)
        r (loop [i 0 seed (:seed m) bs (:blocks m)]
            (if (= i n)
              [seed bs]
              (let [[k s2] (rnd seed (* 2 band))]
                (recur (inc i) s2 (conj bs [(+ (:x m) (- k band)) z half])))))
        left (dec (:rows-left m))]
    (assoc m :seed (first r) :blocks (second r) :rows-left left
           :mode (if (pos? left) :field :funnel) :fi 0 :fc (:x m)
           :next (+ z (if (pos? left) field-gap (* 2 field-gap))))))

;; Row :fi of the hourglass, centred on :fc (the ship's x when the hourglass began).
(defn funnel-row
  [m]
  (let [i (:fi m)
        gap (gap-at i)
        c (:fc m)
        z (:next m)
        bs (conj (:blocks m) [(- c gap half) z wall-half] [(+ c gap half) z wall-half])
        m (assoc m :blocks bs :fi (inc i) :next (+ z wall-gap))
        ;; the stage ends as the ship leaves the neck
        m (if (= i (+ close-rows neck-rows -1)) (assoc m :stage-z z) m)]
    (if (>= (inc i) funnel-rows)
      (assoc m :mode :field :rows-left (+ stage-rows (* 6 (:level m))) :next (+ z (* 2 field-gap)))
      m)))

;; Make rows until the world reaches `far` ahead of the camera.
(defn spawn
  [m]
  (loop [m m]
    (if (> (:next m) (+ (:z m) far))
      m
      (recur (if (= :field (:mode m)) (field-row m) (funnel-row m))))))

;; Drop the blocks behind the camera (the vector runs from near to far).
(defn cull
  [m]
  (let [bs (:blocks m)
        n (count bs)
        z (- (:z m) wall-half)
        k (loop [k 0] (if (and (< k n) (< (second (nth bs k)) z)) (recur (inc k)) k))]
    (if (pos? k) (assoc m :blocks (subvec bs k)) m)))

;; Does a block touch the ship? Only the blocks near the ship's depth are looked at.
(defn hit?
  [m]
  (let [bs (:blocks m)
        n (count bs)
        sz (+ (:z m) ship-ahead)
        x (:x m)
        reach (+ half ship-half)]
    (loop [k 0]
      (if (>= k n)
        false
        (let [b (nth bs k)
              dz (- (second b) sz)]
          (cond
            (> dz (+ wall-half 2)) false
            (and (< (abs dz) (+ (nth b 2) 2)) (< (abs (- (first b) x)) reach)) true
            :else (recur (inc k))))))))
