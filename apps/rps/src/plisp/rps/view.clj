(ns plisp.rps.view
  "Rock Paper Scissors' draw list (CRT1-T6). Contract: apps/rps/CONTRACT.md §5."
  (:require [plisp.rps.art :as art]
            [plisp.view :as v]))

(def ^:private font {:font art/text-font})
(def ^:private centered {:font art/text-font :align :center})

(defn- score [m] (str (:you m) "-" (:calc m)))

(defn- over-text [m]
  (if (= 3 (:you m)) (str "YOU WIN " (score m)) (str "CALC WINS " (score m))))

(defn- box-w
  "Three boxes and their four 2 px gaps fill the width: 40 at 128, 64 at 200."
  [w]
  (quot (- w 8) 3))

(defn- box [scr i cursor?]
  (let [bw (box-w (:w scr)) x (+ 2 (quot (mod (- (:w scr) 8) 3) 2) (* i (+ bw 2))) y (v/y scr :bottom 12 1) t (art/throws i)]
    (cond-> [[:rect x y bw 12]
             [:text (+ x 4) (+ y 2) (str (inc i)) font]
             [:sprite (art/icon t) (+ x (quot bw 2) -4) (inc y)]]
      cursor? (conj [:invert x y bw 12]))))

(defn- panel
  "The panel layout at any size (plisp.view): YOU at a quarter of the width, CALC at three
  quarters, the 24 px hands centred on the screen's height."
  [m {:keys [w h] :as scr}]
  (let [st (:state m) rec (:record m)
        you (v/part w 1 4) calc (v/part w 3 4) mid (v/x scr :center 0)
        hy (v/y scr :center 24) oy (- (quot h 2) 12)]
    (into
     [[:clear]
      [:text 0 0 (str "ROUND " (:round m)) font]
      [:text (v/x scr :right 0 1) 0 (score m) {:font art/text-font :align :right}]
      [:line 0 9 (dec w) 9]]
     (if (= :over st)
       [[:text mid oy (over-text m) centered]
        [:text mid (+ oy 12) (str "W " (:won rec) " L " (:lost rec)) centered]
        [:text mid (+ oy 24) "click for a new match" centered]]
       (concat
        [[:text you 11 "YOU" centered] [:text calc 11 "CALC" centered]]
        (if (= :choose st)
          [[:text calc (+ hy 8) "?" centered]]
          [[:sprite (art/sprite (:pick m)) (- you 12) hy]
           [:sprite (art/sprite (:calc-pick m)) (- calc 12) hy]
           [:text mid (+ hy 8) (art/result-text (:result m)) centered]])
        (mapcat #(box scr % (and (= :choose st) (= % (:cursor m)))) (range 3)))))))

(defn- tiny [m _]
  (let [rec (:record m)
        lines (case (:state m)
                :choose [(str "CALC ? YOU " (art/label (art/throws (:cursor m))))
                         "1 ROCK 2 PAPER 3 SCIS"]
                :reveal [(str "YOU " (art/label (:pick m)))
                         (str "CALC " (art/label (:calc-pick m)))]
                :over [(over-text m) (str "W " (:won rec) " L " (:lost rec))])
        lines (into [(str "R" (:round m) " " (score m))] lines)]
    (into [[:clear]]
          (map-indexed (fn [i s] [:text 0 (* 11 i) s font]) lines))))

(defn draw
  "(draw m screen) -> draw list (§5): the panel layout when (:h screen) >= 48, else the tiny one."
  [m screen]
  (if (>= (:h screen) 48) (panel m screen) (tiny m screen)))
