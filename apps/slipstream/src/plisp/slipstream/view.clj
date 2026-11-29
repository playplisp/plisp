(ns plisp.slipstream.view
  "Slipstream's frame: the horizon, the ground lines, the blocks, the ship and the HUD."
  (:require [plisp.slipstream.view3d :as v]
            [plisp.slipstream.world :as w]
            [plisp.view :as pv]))

;; One wing, 7x7, nose at the top right; the right wing is it flipped. Its outline, 9x9, is drawn
;; first in :white so the ship stands out against a block.
(def wing {:sprite/w 7 :sprite/h 7 :sprite/frames 1 :sprite/bits [2 6 14 30 62 126 254]})
(def wing-edge {:sprite/w 9 :sprite/h 9 :sprite/frames 1
                :sprite/bits [3 128 7 128 15 128 31 128 63 128 127 128 255 128 255 128 255 128]})

;; Draw options, made once: a map written in `draw` would be built again every frame.
(def white {:ink :white})
(def white-flipped {:ink :white :flip :h})
(def flipped {:flip :h})
(def tiny {:font :tiny})
(def tiny-right {:font :tiny :align :right})
(def centred {:align :center})

;; The two wings below the horizon, the one on the inside of a turn raised a pixel.
(defn- ship
  [m]
  (let [cx (pv/x m :center 0)
        y (- (:h m) 12)
        bank (cond (> (:vx m) 1) 1 (< (:vx m) -1) -1 :else 0)
        ly (+ y bank)
        ry (- y bank)]
    [[:sprite wing-edge (- cx 9) (dec ly) white]
     [:sprite wing-edge cx (dec ry) white-flipped]
     [:sprite wing (- cx 8) ly]
     [:sprite wing (inc cx) ry flipped]]))

;; The message over the play: the title, PAUSED, or the crash and how to go again.
(defn- lines
  [m]
  (case (:state m)
    :ready ["SLIPSTREAM" "click to start"]
    :paused ["PAUSED"]
    :dead (conj (:message m) "press to restart")
    []))

;; (draw m screen) -> the horizon, three ground lines 64 apart coming toward you (the first is
;; past the camera's :near), the blocks, the ship, the distance and the stage, a flash on a crash,
;; and the message. Drawn dark on light, then inverted: a night flight.
(defn draw
  [m screen]
  (let [w (:w screen)
        h (:h screen)
        c (v/camera w (:x m) w/cam-h (:z m) (:roll m) (quot (* h 3) 8) 12)
        z0 (* 64 (inc (quot (+ (:z m) 16) 64)))
        out (v/boxes c 16 16 (:blocks m)
                     [[:clear] (v/level c (:cy c)) (v/ground-line c z0) (v/ground-line c (+ z0 64))
                      (v/ground-line c (+ z0 128))])
        out (conj (into out (ship m))
                  [:text 1 0 (str (:score m)) tiny]
                  [:text (pv/x screen :right 0 1) 0 (str "STAGE " (:level m)) tiny-right])
        out (if (and (pos? (:banner m)) (= :playing (:state m)))
              (conj out [:text (pv/x screen :center 0) 8 (str "STAGE " (:level m)) centred])
              out)
        out (if (pos? (:flash m)) (conj out [:dither 0 0 w h 8]) out)
        ls (lines m)
        n (count ls)
        y0 (- (quot h 2) (* 5 n))
        out (if (pos? n)
              (into (conj out [:fill 0 (- y0 2) w (+ 3 (* 10 n)) white])
                    (map-indexed (fn [i s] [:text (pv/x screen :center 0) (+ y0 (* 10 i)) s centred]) ls))
              out)]
    (conj out [:invert 0 0 w h])))
