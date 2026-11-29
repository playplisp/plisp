(ns plisp.view-test
  "plisp.view on the two live screens and the floor (CADR-0197)."
  (:require [clojure.test :refer [deftest is]]
            [plisp.view :as v]))

(def sharp {:w 200 :h 120})
(def tft {:w 160 :h 120})

(deftest anchors-place-from-each-side
  (is (= 0 (v/x sharp :left 10)))
  (is (= 95 (v/x sharp :center 10)))
  (is (= 189 (v/x sharp :right 10 1)))
  (is (= 70 (v/x tft :center 20)))
  (is (= 116 (v/y tft :bottom 4)))
  (is (= [189 114] (v/at sharp [:right :bottom] [10 4] [1 2]))))

(deftest parts-and-the-safe-area
  (is (= 66 (v/part 200 1 3)))
  (is (= [20 0 160 120] (v/safe sharp)))
  (is (= [0 0 160 120] (v/safe tft)))
  (is (= [:group {:at [20 0] :clip [0 0 160 120]} [:fill 0 0 1 1]] (v/in-safe sharp [:fill 0 0 1 1]))))

(def old {:w 128 :h 64})

(deftest measure
  (is (= 0 (v/text-w "" :tiny)))
  (is (= [11 17 18] [(v/text-w "abc" :tiny) (v/text-w "abc" :small) (v/text-w "abc" nil)]))
  (is (= 17 (v/text-w "abc" :lcd5x7))))

(deftest gaps-and-64-row-numbers
  (is (= 44 (v/between 12 103 27)))
  (is (= [26 48 39] [(v/from-64 old 26) (v/from-64 sharp 26) (v/from-64 {:w 160 :h 96} 26)])))

(deftest split-and-cells
  (is (= [[0 144] [144 56]] (v/split 200 :fill 56)) "a sidebar")
  (is (= [[0 32] [32 37] [69 36] [105 32]] (v/split 137 32 :fill :fill 32)) "the odd pixel to the first fill")
  (is (= [[0 100] [100 100]] (v/split 150 100 100)) "no fill: fixed sizes as given")
  (doseq [w [128 160 200 201 202]]
    (let [bw (quot (- w 8) 3) x0 (+ 2 (quot (mod (- w 8) 3) 2))]
      (is (= (mapv (fn [i] [(+ x0 (* i (+ bw 2))) bw]) (range 3)) (v/cells w 3 2)) (str "RPS's boxes at " w))))
  (is (= [[2 0] [4 0]] (v/cells 5 2 2)) "too narrow: size 0")
  (is (= [] (v/cells 100 0 2)))
  (is (= [[0 0] [0 56]] (v/split 10 :fill 56)) "fixed sizes past the total"))

(deftest rows-and-stacks
  (is (= [10 21 32 43] (v/rows 10 54 11)))
  (is (= [10 21] (v/rows 10 54 11 2)))
  (is (= [] (v/rows 10 15 11)))
  (is (= [] (v/rows 0 10 0)) "a pitch of 0 gives no rows, never a hang")
  (is (= [] (v/stack-up [:a] 0 10 0)))
  (is (= [[98 :c] [109 :d]] (v/stack-up [:a :b :c :d] 95 120 11)))
  (is (= [[87 :a] [98 :b] [109 :c]] (v/stack-up [:a :b :c] 60 120 11))))

(deftest list-windows
  ;; 128 x 64 under the 9-row strip: 5 rows of 11, the focus in the middle
  (is (= {:top 9 :rows 5 :start -1} (v/list-window 10 0 9 64 11)))
  (is (= {:top 9 :rows 5 :start 3} (v/list-window 10 5 9 64 11)))
  (is (= {:top 9 :rows 5 :start 6} (v/list-window 10 9 9 64 11)) "stops at the end bumper")
  ;; 200 x 120: 10 rows fit, 9 used, three apps and their bumpers are centred
  (is (= {:top 37 :rows 5 :start -1} (v/list-window 3 1 9 120 11)))
  (is (= {:top 15 :rows 9 :start -1} (v/list-window 7 6 9 120 11)) "n + 2 fills the window: no shrink")
  (is (= {:top 26 :rows 6 :start -1} (v/list-window 4 3 9 120 11)) "an even n + 2, as draw_tall_wheel"))

(deftest sizes-and-scales
  (is (= 2 (v/fit-scale [16 16] [144 40] 1 2)))
  (is (= 1 (v/fit-scale [16 16] [72 21] 1 2)) "Pet at 128 x 64 stays at its own size")
  (is (= 4 (v/fit-scale [50 7] [10 10] 4 6)) "lo when nothing fits")
  (let [m {[128 64] :small [200 120] :big [160 120] :mid}]
    (is (= :big (v/for-size sharp m)))
    (is (= :mid (v/for-size tft m)))
    (is (= :small (v/for-size old m)))
    (is (nil? (v/for-size {:w 100 :h 50} m)))))

(deftest cover-and-fractions
  (is (= 5 (v/cover 200 52 20)) "Flap's pipes on 200 wide")
  (is (= 3 (v/cover 128 52 20)))
  (is (= [500 -25 1000 0] [(v/frac 200 100) (v/frac 200 -5) (v/frac 200 200) (v/frac 0 5)]))
  (is (= [100 -5 80] [(v/unfrac 200 500) (v/unfrac 200 -25) (v/unfrac 160 500)])))
