(ns plisp.pet.view
  "Pocket Pet's draw list: the panel layout (h >= 48) and the tiny layout (CRT1-T7). Contract:
  apps/pet/CONTRACT.md §5. CRT1-T0 stub."
  (:require [plisp.pet.art :as art]
            [plisp.pet.menu :as menu]
            [plisp.pet.rules :as rules]
            [plisp.view :as v]))

(def ^:private f {:font :lcd5x7})

(defn- hatched? [p] (contains? #{:baby :child :adult} (:stage p)))

(defn- creature-sprite [p frame]
  (case (:stage p)
    :egg (art/egg (mod frame 2))
    :dead art/stone
    (art/creature (:species p) (:stage p) (:form p) (mod frame 2))))

(defn- status-bar [p]
  (let [n (count (:poops p))]
    (concat
     (for [i (range 4)] [:sprite (if (< i (:hunger p)) :pet/heart :pet/heart-empty) (* 7 i) 1])
     (for [i (range 4)] [:sprite (if (< i (:happy p)) :pet/heart :pet/heart-empty) (+ 32 (* 7 i)) 1])
     (when (pos? n) [[:sprite :pet/poop 64 1] [:text 72 1 (str n) f]])
     (when (:sick? p) [[:sprite :pet/sick 84 1]])
     (when (:asleep? p) [[:sprite :pet/moon 96 1]]))))

(defn- two-digits [n] (if (< n 10) (str "0" n) (str n)))

(def ^:private max-chars "lcd5x7 characters that fit from px + 2 in the 56 px panel." 9)

(defn- fit
  "`s` as the panel shows it: a known short label, else cut to the panel's width."
  [s n]
  (let [s (get art/short-labels s s)]
    (if (> (count s) n) (subs s 0 n) s)))

(defn- screen-lines [p screen]
  (case screen
    :status [(or (:name p) "")
             (str "Day " (if (:born p) (inc (quot (- (:t p) (:born p)) rules/day-ms)) 1))
             (str "Gen " (:generation p))
             (name (rules/mood p))]
    :memorial (mapv (fn [e] (let [tail (str " d" (:days e))]
                              (str (fit (or (:name e) "") (max 0 (- max-chars (count tail)))) tail)))
                    (take-last 4 (:memorial p)))
    :bedtime [(str (two-digits (quot (:bedtime p) 60)) ":" (two-digits (mod (:bedtime p) 60)))]
    []))

(defn- screen-title [screen] (art/labels screen))

(defn- panel [m px h]
  (let [p (:pet m)
        {:keys [path cursor screen]} (:menu m)
        x (+ px 2)]
    (cond
      (= :egg (:stage p))
      (let [prog (min 52 (quot (* 52 (- (:t p) (:laid-at p))) rules/egg-ms))]
        (concat [[:text x 11 "Egg" f] [:text x 20 "Hatching" f] [:rect x 30 52 6]]
                (when (pos? prog) [[:fill x 30 prog 6]])))

      screen
      (cons [:text x 11 (fit (screen-title screen) max-chars) f]
            (map-indexed (fn [i s] [:text x (+ 20 (* 9 i)) (fit s max-chars) f]) (screen-lines p screen)))

      :else
      (let [tree (menu/tree p)
            rs (menu/rows tree path)
            t (if (seq path) (str "<" (:label (get tree (first path)))) (art/labels :root))
            tp (menu/top cursor)]
        (cons [:text x 11 (fit t max-chars) f]
              (mapcat
               (fn [k]
                 (when-let [row (get rs (+ tp k))]
                   (let [y (+ 19 (* 9 k))]
                     (concat [[:text x (inc y) (fit (:label row) max-chars) f]]
                             (when-not (:enabled? row) [[:dither px y 56 9 8]])
                             (when (= (+ tp k) cursor) [[:invert px y 56 9]])))))
               (range 5)))))))

(defn- big
  "The pet is drawn twice the size on a tall screen (h >= 96), so it fills the room as it does
  at 128 x 64; else at its own size."
  [h]
  (if (>= h 96) 2 1))

(defn- sprite-at [id x y k]
  (if (= k 1) [:sprite id x y] [:sprite id x y {:scale k}]))

(defn- draw-panel [m {:keys [w h] :as scr}]
  (let [p (:pet m) frame (:frame m 0)
        rw (- w 56) px rw
        k (big h)
        floor (v/y scr :bottom 0 6)]
    (vec
     (concat
      [[:clear]]
      (when (hatched? p) (status-bar p))
      [[:line 0 9 (dec w) 9] [:line 0 floor (dec rw) floor]
       (sprite-at (creature-sprite p frame) (- (quot rw 2) (* 8 k)) (- floor (* 16 k)) k)]
      ;; poops stay at their own size, left of the pet, so they never cover it
      (map-indexed (fn [i _] [:sprite :pet/poop (+ 2 (* 9 i)) (- floor 8)]) (:poops p))
      (when (and (hatched? p) (not (:lights? p))) [[:invert 0 10 rw (- h 10)]])
      [[:line px 10 px (dec h)]]
      (panel m px h)))))

(defn- draw-tiny [m {:keys [w h] :as scr}]
  (let [p (:pet m) frame (:frame m 0)
        {:keys [path cursor]} (:menu m)
        n (count (:poops p))
        label (if (= :egg (:stage p))
                "Hatching"
                (:label (get (menu/rows (menu/tree p) path) cursor)))]
    (vec
     (concat
      [[:clear]]
      (when (hatched? p)
        [[:text 0 0 (str "H" (:hunger p) " J" (:happy p) (when (pos? n) (str " P" n))
                         (when (:sick? p) " +") (when (:asleep? p) " z"))
          {:font :tiny}]])
      [[:line 0 (- h 2) (dec w) (- h 2)]
       [:sprite (creature-sprite p frame) (v/x scr :center 16) (- h 18)]]
      (map-indexed (fn [i _] [:sprite :pet/poop (+ 2 (* 9 i)) (- h 9)]) (:poops p))
      (when (and (hatched? p) (not (:lights? p))) [[:invert 0 7 w (- h 7)]])
      (when label [[:text (v/x scr :right 0 1) 0 label {:font :tiny :align :right}]])))))

(defn draw
  "(draw m screen) -> draw list (§5)."
  [m screen]
  (if (< (:h screen) 48) (draw-tiny m screen) (draw-panel m screen)))
