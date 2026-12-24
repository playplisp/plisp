(ns plisp.resistor
  "Resistor: read the color bands. Turn to pick a color, click for the next band. Leave
  band 5 on none for 4 bands. After the ohms, click for a new one, or turn up for earlier ones: a
  click there edits a copy."
  (:require [plisp.app :refer [defapp]]
            [plisp.game :refer [defsprite]]
            [plisp.view :as v]))


(def end-empty
  [".........XXXXXXXXXXX....."
   ".......X............XX..."
   "......X.X.......X.....X.."
   ".....X.................XX"
   ".....X..X.......X........"
   "....X...................."
   "....X...X.......X........"
   "....X...................."
   "....X...X.......X........"
   "....X...................."
   "....X...X.......X........"
   "....X...................."
   "XXXXXX..X.......X........"
   "XXXXXX..................."
   "....X...X.......X........"
   "....X...................."
   "....X...X.......X........"
   "....X...................."
   "....X...X.......X........"
   "....X...................."
   "....X...X.......X........"
   "....X...................X"
   ".....X..X.......X.....X.."
   ".....X..............X..XX"
   "......X.X.......X.X...X.."
   ".......X............XX..."
   ".........XXXXXXXXXXX....."])

(def end-band
  ["........XXXXXXXXXXXX....."
   ".......XXXXXXXXXX...XX..."
   "......X.XXXXXXXXX.....X.."
   ".....X..XXXXXXXXX......XX"
   ".....X..XXXXXXXXX........"
   "....X...XXXXXXXXX........"
   "....X...XXXXXXXXX........"
   "....X...XXXXXXXXX........"
   "....X...XXXXXXXXX........"
   "....X...XXXXXXXXX........"
   "....X...XXXXXXXXX........"
   "....X...XXXXXXXXX........"
   "XXXXXX..XXXXXXXXX........"
   "XXXXXX..XXXXXXXXX........"
   "....X...XXXXXXXXX........"
   "....X...XXXXXXXXX........"
   "....X...XXXXXXXXX........"
   "....X...XXXXXXXXX........"
   "....X...XXXXXXXXX........"
   "....X...XXXXXXXXX........"
   "....X...XXXXXXXXX........"
   "....X...XXXXXXXXX.......X"
   ".....X..XXXXXXXXX.....X.."
   ".....X..XXXXXXXXX...X..XX"
   "......X.XXXXXXXXX.X...X.."
   ".......XXXXXXXXXX...XX..."
   "........XXXXXXXXXXXX....."])

(def body-empty
  ["........................."
   "........................."
   "........................."
   "XXXXXXXXXXXXXXXXXXXXXXXXX"
   "........................."
   "........X.......X........"
   "........................."
   "........X.......X........"
   "........................."
   "........X.......X........"
   "........................."
   "........X.......X........"
   "........................."
   "........X.......X........"
   "........................."
   "........X.......X........"
   "........................."
   "........X.......X........"
   "........................."
   "........X.......X........"
   "........................."
   "X.X.X.X.X.......X.X.X.X.X"
   "........................."
   "XXXXXXXXXXXXXXXXXXXXXXXXX"
   "........................."
   "........................."
   "........................."])

(def body-band
  ["........................."
   "........................."
   "........................."
   "XXXXXXXXXXXXXXXXXXXXXXXXX"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "........XXXXXXXXX........"
   "X.X.X.X.XXXXXXXXX.X.X.X.X"
   "........XXXXXXXXX........"
   "XXXXXXXXXXXXXXXXXXXXXXXXX"
   "........................."
   "........................."
   "........................."])

(defsprite pieces end-empty end-band body-empty body-band)

;; The color names in 3 x 5 letters.
(def n-black
  ["..XX..X....X...XX.X.X.."
   "..X.X.X...X.X.X...X.X.."
   "..XX..X...XXX.X...XX..."
   "..X.X.X...X.X.X...X.X.."
   "..XX..XXX.X.X..XX.X.X.."])

(def n-brown
  ["..XX..XX..XXX.X.X.XX..."
   "..X.X.X.X.X.X.X.X.X.X.."
   "..XX..XX..X.X.X.X.X.X.."
   "..X.X.X.X.X.X.XXX.X.X.."
   "..XX..X.X.XXX.X.X.X.X.."])

(def n-red
  ["......XX..XXX.XX......."
   "......X.X.X...X.X......"
   "......XX..XX..X.X......"
   "......X.X.X...X.X......"
   "......X.X.XXX.XX......."])

(def n-orange
  ["XXX.XX...X..XX...XX.XXX"
   "X.X.X.X.X.X.X.X.X...X.."
   "X.X.XX..XXX.X.X.X.X.XX."
   "X.X.X.X.X.X.X.X.X.X.X.."
   "XXX.X.X.X.X.X.X..XX.XXX"])

(def n-yellow
  ["X.X.XXX.X...X...XXX.X.X"
   "X.X.X...X...X...X.X.X.X"
   ".X..XX..X...X...X.X.X.X"
   ".X..X...X...X...X.X.XXX"
   ".X..XXX.XXX.XXX.XXX.X.X"])

(def n-green
  ["...XX.XX..XXX.XXX.XX..."
   "..X...X.X.X...X...X.X.."
   "..X.X.XX..XX..XX..X.X.."
   "..X.X.X.X.X...X...X.X.."
   "...XX.X.X.XXX.XXX.X.X.."])

(def n-blue
  ["....XX..X...X.X.XXX...."
   "....X.X.X...X.X.X......"
   "....XX..X...X.X.XX....."
   "....X.X.X...X.X.X......"
   "....XX..XXX.XXX.XXX...."])

(def n-violet
  ["X.X.XXX.XXX.X...XXX.XXX"
   "X.X..X..X.X.X...X....X."
   "X.X..X..X.X.X...XX...X."
   "X.X..X..X.X.X...X....X."
   ".X..XXX.XXX.XXX.XXX..X."])

(def n-gray
  [".....XX.XX...X..X.X...."
   "....X...X.X.X.X.X.X...."
   "....X.X.XX..XXX..X....."
   "....X.X.X.X.X.X..X....."
   ".....XX.X.X.X.X..X....."])

(def n-white
  ["..X.X.X.X.XXX.XXX.XXX.."
   "..X.X.X.X..X...X..X...."
   "..X.X.XXX..X...X..XX..."
   "..XXX.X.X..X...X..X...."
   "..X.X.X.X.XXX..X..XXX.."])

(def n-gold
  [".....XX.XXX.X...XX....."
   "....X...X.X.X...X.X...."
   "....X.X.X.X.X...X.X...."
   "....X.X.X.X.X...X.X...."
   ".....XX.XXX.XXX.XX....."])

(def n-silver
  [".XX.XXX.X...X.X.XXX.XX."
   "X....X..X...X.X.X...X.X"
   ".X...X..X...X.X.XX..XX."
   "..X..X..X...X.X.X...X.X"
   "XX..XXX.XXX..X..XXX.X.X"])

(defsprite tags
  n-black n-brown n-red n-orange n-yellow n-green
  n-blue n-violet n-gray n-white n-gold n-silver)

(def ohm-sign
  [".XXX."
   "X...X"
   "X...X"
   "X...X"
   "X...X"
   ".X.X."
   "XX.XX"])

(defsprite ohm ohm-sign)

(def marker-down
  ["XXXXXXX"
   ".XXXXX."
   "..XXX.."
   "...X..."])

(defsprite marker marker-down)


;; A color is its code: 0 to 9, then gold, silver and none.
(def color-names ["black" "brown" "red" "orange" "yellow" "green" "blue" "violet" "gray" "white"
                  "gold" "silver" "none"])
(def gold 10)
(def silver 11)
(def none 12)

;; The tolerance of a color, in text (IEC 60062:2016).
(def tolerances {1 "1" 2 "2" 3 ".05" 4 ".02" 5 ".5" 6 ".25" 7 ".1" 8 ".01" 10 "5" 11 "10"})
(def tolerance-colors [1 2 3 4 5 6 7 8 10 11])
(def digit-colors [0 1 2 3 4 5 6 7 8 9])

(def first-colors [1 0 2 10 12])
(def log-size 20)
(def fly-frames 4)

(defn choices
  "The colors band i can have, after the bands before it."
  [bands i]
  (cond
    (= i 0) (vec (rest digit-colors))
    (= i 1) digit-colors
    (= i 2) (conj digit-colors gold silver)
    ;; gold or silver in band 3 multiplies; band 4 is then the last
    (= i 3) (if (>= (get bands 2) gold) tolerance-colors (conj digit-colors gold silver))
    (>= (get bands 2) gold) [none]
    (contains? tolerances (get bands 3)) (into [none] tolerance-colors)
    :else tolerance-colors))

(defn pow10 [n]
  (reduce (fn [a _] (* a 10)) 1 (range n)))

(defn- hundredths
  [d c]
  (cond (= c gold) (* d 10)
        (= c silver) d
        :else (* d 100 (pow10 c))))

(defn value
  "The resistance in 1/100 ohm."
  [bands]
  (let [[a b c d e] bands
        two (+ (* 10 a) b)]
    (if (= e none)
      (hundredths two c)
      (hundredths (+ (* 10 two) c) d))))

(defn- decimals
  [n]
  (cond (zero? n) ""
        (zero? (rem n 10)) (str "." (quot n 10))
        (< n 10) (str ".0" n)
        :else (str "." n)))

(defn- in-unit [v unit]
  (str (quot v unit) (decimals (quot (* 100 (rem v unit)) unit))))

(defn ohms
  "The resistance as text, with k, M or G."
  [bands]
  (let [v (value bands)]
    (cond (>= v 100000000000) (str (in-unit v 100000000000) "G")
          (>= v 100000000) (str (in-unit v 100000000) "M")
          (>= v 100000) (str (in-unit v 100000) "k")
          :else (in-unit v 100))))

(defn tolerance [bands]
  (get tolerances (if (= none (get bands 4)) (get bands 3) (get bands 4))))

;; :mode :pick, :done or :look (the list). :bands, nil where unset; :i the band, :cur its color.
;; :log the checked ones, :at the one shown. :hold waits for a click. :fly a name going up.

(defn- one-of? [x xs] (boolean (some (fn [c] (= c x)) xs)))

(defn enter
  [m i]
  (let [cs (choices (:bands m) i)
        c (or (get (:bands m) i) (get first-colors i))]
    (assoc m :i i :typed false :cur (if (one-of? c cs) c (first cs)))))

(defn begin [m bands]
  (enter (assoc m :mode :pick :bands bands :fly nil) 0))

(defn- index-of [xs x]
  (loop [k 0]
    (cond (= k (count xs)) 0
          (= x (get xs k)) k
          :else (recur (inc k)))))

(defn turn
  "n detents, + toward the top: the color before, or an earlier resistor."
  [m n]
  (if (= :pick (:mode m))
    (let [cs (choices (:bands m) (:i m))]
      (assoc m :cur (get cs (mod (- (index-of cs (:cur m)) n) (count cs)))))
    (let [end (count (:log m))
          p (max 0 (min end (- (if (= :done (:mode m)) end (:at m)) n)))]
      (if (= p end)
        (assoc m :mode :done :at (dec end) :fly nil)
        (assoc m :mode :look :at p :fly nil)))))

(defn click
  [m]
  (cond
    (= :done (:mode m)) [(begin m [nil nil nil nil nil]) []]
    (= :look (:mode m)) [(begin m (get (:log m) (:at m))) []]
    :else
    (let [i (:i m)
          c (:cur m)
          m (assoc m :bands (assoc (:bands m) i c)
                   :fly (if (= c none) nil {:i i :c c :n 0}))]
      (if (< i 4)
        [(enter m (inc i)) []]
        (let [log (conj (:log m) (:bands m))
              log (if (> (count log) log-size) (vec (rest log)) log)]
          [(assoc m :mode :done :log log :at (dec (count log)))
           [[:store/put :resistor/log {:v 1 :log log}]]])))))

(defn type-color
  "A digit key: that color, if the band can have it. On a result it starts a new resistor."
  [m d]
  (let [m (if (= :done (:mode m)) (begin m [nil nil nil nil nil]) m)]
    (if (and (= :pick (:mode m)) (one-of? d (choices (:bands m) (:i m))))
      (assoc m :cur d :typed true)
      m)))

(defn step
  [m]
  (let [f (:fly m)]
    (cond (nil? f) m
          (>= (inc (:n f)) fly-frames) (assoc m :fly nil)
          :else (assoc m :fly (assoc f :n (inc (:n f)))))))

(defn- good?
  [bands]
  (and (vector? bands) (= 5 (count bands))
       (every? integer? bands)
       (every? (fn [i] (one-of? (get bands i) (choices bands i))) (range 5))))

(defn migrate
  "The saved list, or an empty one."
  [s]
  (if (and (map? s) (= 1 (:v s)) (vector? (:log s)))
    (let [log (filterv good? (:log s))]
      (vec (drop (max 0 (- (count log) log-size)) log)))
    []))

(defn init [cx]
  (let [log (migrate (get-in cx [:saved :resistor/log]))]
    [(assoc (begin {:log log :at 0 :map false} [nil nil nil nil nil]) :hold true) []]))

(def digit-keys {:k/d0 0 :k/d1 1 :k/d2 2 :k/d3 3 :k/d4 4 :k/d5 5 :k/d6 6 :k/d7 7 :k/d8 8 :k/d9 9})

(defn- press [m] (if (:hold m) [(assoc m :hold false) []] (click m)))

(defn update-fn
  "Handles one event. The first click only closes the help."
  [m ev cx]
  (let [tag (first ev)
        k (second ev)
        m (if (= tag :frame) m (assoc m :map false))
        go (assoc m :hold false)]
    (cond
      (= tag :wheel/turn) [(turn go k) []]
      (= tag :wheel/click) (press m)
      (= tag :frame) [(step m) []]
      (= tag :app/resume) [(assoc m :hold true :fly nil) []]
      (= k :k/shift) [(assoc m :map (= tag :key)) []]
      (= tag :key) (cond (contains? digit-keys k) [(type-color go (get digit-keys k)) []]
                         (= k :k/add) [(turn go -1) []]
                         (= k :k/sub) [(turn go 1) []]
                         (= k :k/eq) (press m)
                         :else [m []])
      :else [m []])))

(defn subscriptions [m] {:frames (if (:fly m) 20 0)})


(defn- middle [i] (+ 13 (* 25 i)))

(defn- piece [bands i]
  (let [c (get bands i)
        band (if (or (nil? c) (= c none)) 0 1)
        x (+ 1 (* 25 i))]
    (cond (= i 0) [:sprite pieces x 12 {:frame band}]
          (= i 4) [:sprite pieces x 12 {:frame band :flip :h}]
          :else [:sprite pieces x 12 {:frame (+ 2 band)}])))

(defn- name-tag [c x y] [:sprite tags (- x 11) y {:frame c}])

(defn- flying [f]
  (let [x (middle (:i f))]
    (name-tag (:c f)
              (+ 63 (quot (* (- x 63) (:n f)) fly-frames))
              (- 44 (quot (* 43 (:n f)) fly-frames)))))

(defn- tag-list [bands fly]
  (vec (keep (fn [i]
               (let [c (get bands i)]
                 (if (or (nil? c) (= c none) (and fly (= i (:i fly))))
                   nil
                   (name-tag c (middle i) 1))))
             (range 5))))

(defn- ed [s] (if (>= (:h s) v/min-h) 3 0))

(defn- answer
  [bands w h e]
  (let [tol (str "±" (tolerance bands) "%")
        x (- w (max 1 e) (* 6 (count tol)))
        y (- h 11)]
    [[:text x y tol]
     [:sprite ohm (- x 8) (inc y)]
     [:text (- x 10) y (ohms bands) {:align :right}]]))

(def key-map
  ["0-9 PICK A COLOR" "TURN, + -  ANOTHER" "CLICK, = NEXT BAND" "LIST: UP, CLICK EDITS"])

(defn- draw-map [scr]
  (let [w (:w scr) e (ed scr)]
    (into [[:clear] [:text (quot w 2) (max 1 e) "KEYS" {:align :center}] [:line e (+ 11 e) (- w 1 e) (+ 11 e)]]
          (map-indexed (fn [i t] [:text (max 1 e) (+ 15 e (* 11 i)) t]) key-map))))

(defn- draw-bands [m {:keys [w h] :as scr}]
  (let [e (ed scr)
        pick (= :pick (:mode m))
        look (= :look (:mode m))
        bands (if pick (:bands m) (get (:log m) (:at m)))
        word (cond (:hold m) "click to go on"
                   pick (str "< " (get color-names (:cur m)) " >")
                   look (str "edit " (inc (:at m)) "/" (count (:log m)))
                   :else "new")
        ox (quot (- w 128) 2)
        oy (quot (- h 64) 2)
        y (+ oy 24)
        g (cond-> (-> [:group {:at [ox oy]}]
                      (into (tag-list bands (:fly m)))
                      (into (mapv (fn [i] (piece bands i)) (range 5))))
            pick (conj [:sprite marker (- (middle (:i m)) 3) 8])
            (or pick (:hold m)) (conj [:text 64 41 word {:align :center}])
            (and look (not (:hold m))) (conj [:text 1 41 word])
            (:fly m) (conj (flying (:fly m))))]
    (cond-> [[:clear] [:fill e y (- (inc ox) e) 2] [:fill (+ ox 126) y (- w ox 126 e) 2] g]
      (not (or pick look (:hold m))) (conj [:text (max 1 e) (- h 11) word])
      (not pick) (into (answer bands w h e)))))

(defn draw [m scr] (if (:map m) (draw-map scr) (draw-bands m scr)))


(def demo-keys [:k/d1 :k/d2 :k/d3 :k/d4 :k/d5 :k/d6])

(defn demo
  "Types three colors, clicks on, and lets a result stand a moment."
  [m cx]
  (cond
    (:hold m) :click
    (= :done (:mode m)) (if (= :done (:mode (:late cx))) :click nil)
    (or (= :look (:mode m)) (:typed m) (> (:i m) 2)) :click
    :else (get demo-keys (mod (:rand cx) (if (= 2 (:i m)) 4 6)))))

(defapp resistor
  {:id :plisp/resistor :name "Resistor" :version 1 :demo-every 800 :screen :stretch
   :help {:lines ["TURN   PICK A COLOR" "CLICK  NEXT BAND" "4 BANDS: LEAVE 5 NONE" "THEN UP  EARLIER ONES" "HOLD SHIFT  KEYS"] :theme :light}
   :keys {:wheel "pick a color, list" :click "next band, edit"
          [:d0 :d1 :d2 :d3 :d4 :d5 :d6 :d7 :d8 :d9] "pick by code"
          [:add :sub] "next, last color" :eq "as a click" :shift "hold: key map"}
   :requires #{:display/at-least-128x32} :input #{:raw}
   :store {:resistor/log 512}}
  :init   init
  :update update-fn
  :view   draw
  :demo   demo
  :subs   subscriptions)
