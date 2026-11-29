(ns plisp.slipstream.view3d
  "Slipstream's pseudo-3D: a camera and solid boxes, drawn in perspective with fills and lines.")

;; Kept small: every form read stays in the heap as code, and the device heap is 256 KB (the wasm
;; embed meters it the same way). The first Slipstream, on the shared game library and in one
;; file, did not fit. Check a change with the embed e2e test.
;;
;; World units are whole numbers: x to the right, y up from the ground (y 0), z ahead. The camera
;; looks straight down +z. Screen x = cx + f (x - camera x) / depth, and screen y = cy +
;; f (camera y - y) / depth, so (cx, cy) is the vanishing point: the horizon runs through it.
;; :roll tilts the picture as a shear, in 1/1000 px of y per px of x from cx (110 is about 6
;; degrees); a shear keeps vertical edges vertical, so a box face stays one fill. A small roll
;; reads as the camera banking.

;; (camera w x y z roll horizon near) -> a camera on a screen w px wide, at (x, y, z), with a
;; 90 degree view (focal length w/2), the horizon `horizon` px from the top, nothing nearer than
;; `near` drawn. :tl and :tr are the roll's shift at the screen's left and right edges.
(defn camera
  [w x y z roll horizon near]
  (let [cx (quot w 2)]
    {:x x :y y :z z :f cx :cx cx :cy horizon :near near :roll roll :w1 (dec w)
     :tl (- (quot (* roll cx) 1000)) :tr (quot (* roll (- w 1 cx)) 1000)}))

;; (level c y) -> a line across the screen at height y (at cx), tilted by the roll.
(defn level
  [c y]
  [:line 0 (+ y (:tl c)) (:w1 c) (+ y (:tr c))])

;; (ground-line c z) -> the line across the ground at depth z, which must be past :near. Lines a
;; fixed distance apart, moving toward you, show speed.
(defn ground-line
  [c z]
  (level c (+ (:cy c) (quot (* (:f c) (:y c)) (- z (:z c))))))

;; out with one face of a box added: a fill at depth d. l and r are f times its left and right
;; edges from the camera, t and u f times its top and bottom below the eye. Tilted at its middle.
(defn- slab
  [out c l r t u d]
  (let [cx (:cx c)
        x0 (+ cx (quot l d))
        x1 (+ cx (quot r d))
        y0 (+ (:cy c) (quot t d))]
    (conj out [:fill x0 (+ y0 (quot (* (:roll c) (- (+ x0 x1) cx cx)) 2000))
               (- x1 x0 -1) (- (quot u d) (quot t d) -1)])))

(def white-ink {:ink :white})

;; (boxes c w h bs out) -> out with the draw list of solid boxes w wide and h tall standing on the ground, one
;; for each [x z d] in bs: centred on x, from z - d (its front) to z + d. bs runs near to far; the
;; far ones are drawn first, so a near box covers them. A box is its back face and then its front
;; face, which together show its top and the side that faces the middle, then the front's top
;; edge in :white so boxes in a row read apart. A box under 8 px wide is one fill at its middle.
;; Built for a frame budget: a box off the side of the view is skipped before it is projected,
;; and the screen clips the rest.
(defn boxes
  [c w h bs out]
  (let [ex (:x c)
        ez (:z c)
        f (:f c)
        near (:near c)
        hw (quot w 2)
        t (* f (- (:y c) h))
        u (* f (:y c))
        far (quot (* f w) 8)]
    (loop [k (dec (count bs)) out out]
      (if (neg? k)
        out
        (let [b (nth bs k)
              dx (- (first b) ex)
              dz (- (second b) ez)
              d (nth b 2)
              db (+ dz d)]
          (recur
           (dec k)
           (if (or (<= db near) (> (* f (- (abs dx) hw)) (* f db)))
             out
             (let [l (* f (- dx hw))
                   r (* f (+ dx hw))]
               (if (> dz far)
                 (slab out c l r t u dz)
                 (let [df (max near (- dz d))
                       cx (:cx c)
                       roll (:roll c)
                       ax (+ cx (quot l df))
                       bx (+ cx (quot r df))
                       yt (+ (:cy c) (quot t df))]
                   (conj (slab (slab out c l r t u db) c l r t u df)
                         [:line ax (+ yt (quot (* roll (- ax cx)) 1000))
                          bx (+ yt (quot (* roll (- bx cx)) 1000)) white-ink])))))))))))
