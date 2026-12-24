(ns plisp.tally
  "Tally: a counter for the desk. Turn either wheel, or press + and -, to count. Click twice to
  reset; SHIFT then DEL undoes. Hold SHIFT for the key map. SHIFT and 0 mute.
  The count is saved."
  (:require [plisp.app :refer [defapp]]
            [plisp.game :refer [defsprite]]
            [plisp.view :as v]))

;; ---- big digits, 3 x 5, drawn at a scale

(defsprite digits
  ["XXX" "X.X" "X.X" "X.X" "XXX"] [".X." "XX." ".X." ".X." "XXX"] ["XXX" "..X" "XXX" "X.." "XXX"]
  ["XXX" "..X" ".XX" "..X" "XXX"] ["X.X" "X.X" "XXX" "..X" "..X"] ["XXX" "X.." "XXX" "..X" "XXX"]
  ["XXX" "X.." "XXX" "X.X" "XXX"] ["XXX" "..X" ".X." ".X." ".X."] ["XXX" "X.X" "XXX" "X.X" "XXX"]
  ["XXX" "X.X" "XXX" "..X" "XXX"])

;; A speaker, and its waves or a cross.
(defsprite speaker
  ["...X......" "..XX.X..X." "XXXX..X.X." "XXXX..X.X." "XXXX..X.X." "..XX.X..X." "...X......"]
  ["...X......" "..XX......" "XXXX.X.X.." "XXXX..X..." "XXXX.X.X.." "..XX......" "...X......"])

(def most 9999999)
(def reset-ms 1500)
(def map-ms 400)
(def undo-size 20)

(def up-song "tempo=400 step=16\npulse1: duty=50 vol=6 decay=2 C6 E6")
(def down-song "tempo=400 step=16\npulse1: duty=50 vol=6 decay=2 Eb6 C6")

;; ---- SHIFT: a press then a key is the shifted key; held, it shows the key map

(defn- shift-down [m now] (assoc m :sh {:at now :down true}))

(defn- shift-up
  "Let go of SHIFT: after the map it is used up, else it waits for the next key."
  [m now]
  (let [sh (:sh m)]
    (if (and sh (or (:used sh) (>= (- now (:at sh)) map-ms))) (assoc m :sh nil) (assoc m :sh (when sh {:at (:at sh) :down false})))))

(defn showing-map? [m]
  (let [sh (:sh m)] (boolean (and sh (:down sh) (>= (- (:now m) (:at sh)) map-ms)))))

;; ---- the count

(defn- muted? [cx]
  (let [s (:sound cx)] (or (= :muted (:output s)) (= :none (:output s)) (= 0 (:volume s)))))

(defn- save [n] [:store/put :tally/n {:v 1 :n n}])

(defn change
  "The count moved by d (kept in 0 .. most), with its sound and its save."
  [m d]
  (let [n (max 0 (min most (+ (:n m) d)))]
    (if (= n (:n m))
      [(assoc m :arm nil) []]
      [(assoc m :n n :arm nil :undo (vec (take-last undo-size (conj (:undo m) (:n m)))))
       [[:chip/song (if (pos? d) up-song down-song)] (save n)]])))

(defn click
  "The first click arms the reset, a second within reset-ms resets."
  [m now]
  (if (and (:arm m) (< (- now (:arm m)) reset-ms))
    (if (zero? (:n m))
      [(assoc m :arm nil) []]
      [(assoc m :n 0 :arm nil :undo (vec (take-last undo-size (conj (:undo m) (:n m))))) [(save 0)]])
    [(assoc m :arm now) []]))

(defn undo [m]
  (if (empty? (:undo m))
    [m []]
    (let [n (peek (:undo m))]
      [(assoc m :n n :arm nil :undo (pop (:undo m))) [(save n)]])))

(defn init [cx]
  (let [s (get-in cx [:saved :tally/n])
        n (if (and (map? s) (= 1 (:v s)) (integer? (:n s))) (max 0 (min most (:n s))) 0)]
    [{:n n :undo [] :arm nil :sh nil :now (:now cx) :hold true :mute (muted? cx)} []]))

(defn- key-action [m k now]
  (let [shifted (:sh m)
        m (assoc m :sh (when (and shifted (:down shifted)) (assoc shifted :used true)))]
    (cond
      (and shifted (= k :k/del)) (undo m)
      (= k :k/add) (change m 1)
      (= k :k/sub) (change m -1)
      (= k :k/eq) (click m now)
      :else [m []])))

(defn update-fn
  "Handles one event. The first click only closes the instructions."
  [m ev cx]
  (let [now (:now cx)
        m (assoc m :now now :mute (muted? cx))
        tag (first ev)
        k (second ev)
        go (assoc m :hold false)]
    (cond
      (= tag :wheel/turn) (change go k)
      (= tag :wheel/click) (if (:hold m) [go []] (click go now))
      (= tag :app/resume) [(assoc m :hold true :sh nil :arm nil) []]
      (and (= tag :key) (= k :k/shift)) [(shift-down m now) []]
      (and (= tag :key/up) (= k :k/shift)) [(shift-up m now) []]
      (= tag :key) (if (:hold m) [go []] (key-action go k now))
      :else [m []])))

(defn subscriptions [m]
  (let [sh (:sh m)]
    (cond (and sh (:down sh) (not (showing-map? m))) {:timer (+ (:at sh) map-ms)}
          (:arm m) {:timer (+ (:arm m) reset-ms)}
          :else {})))

;; ---- drawing

(defn- number-width [n scale] (- (* 4 scale (count (str n))) scale))

(defn- scale-for
  "The biggest digit scale that fits the screen: 4 at 128 x 64, 6 from 120 tall, smaller for a long count."
  [n scr]
  (loop [k (max 4 (min 6 (quot (:h scr) 20)))]
    (if (or (<= k 1) (<= (number-width n k) (- (:w scr) 4))) k (recur (dec k)))))

(defn- big-number
  "n in big digits at `scale`, centered on x, top at y."
  [n scale x y]
  (let [s (str n)
        x0 (- x (quot (number-width n scale) 2))]
    (vec (map-indexed (fn [i c] [:sprite digits (+ x0 (* i 4 scale)) y
                                 {:frame (- (int c) 48) :scale scale}])
                      s))))

(def key-map
  ["+ - OR TURN   COUNT" "CLICK CLICK   RESET" "SHIFT DEL     UNDO" "SHIFT 0       MUTE"])

(defn- edge
  "Dots kept clear at the top and the sides: none at 128 x 64 (the title sits on row 0), 3 once the screen
  is the 200 x 120 panel's size."
  [scr]
  (if (>= (:h scr) v/min-h) 3 0))

(defn- draw-map [scr]
  (let [x0 (v/x scr :center (- (* 6 (apply max (map count key-map))) 4))]
    (into [[:clear] [:fill (edge scr) (edge scr) (- (:w scr) (* 2 (edge scr))) 11] [:text (v/x scr :center 0) (inc (edge scr)) "KEYS" {:align :center :ink :white}]]
          (map-indexed (fn [i s] [:text x0 (+ 14 (edge scr) (* 12 i)) s]) key-map))))

(defn draw [m scr]
  (if (showing-map? m)
    (draw-map scr)
    (let [armed (and (:arm m) (< (- (:now m) (:arm m)) reset-ms))
          foot (cond (:hold m) "click to go on"
                     armed "click again: reset"
                     (:sh m) "SHIFT ..."
                     :else "hold SHIFT for keys")]
      (-> [[:clear] [:text (max 1 (edge scr)) (edge scr) "TALLY" {:font :small}]
           [:sprite speaker (v/x scr :right 10 (max 1 (edge scr))) (edge scr) {:frame (if (:mute m) 1 0)}]]
          (into (let [k (scale-for (:n m) scr)]
                  ;; the digits in the middle of the space between the title and the foot line
                  (big-number (:n m) k (v/x scr :center 0) (+ 4 (v/y {:h (- (:h scr) 16)} :center (* 5 k))))))
          (conj [:text (v/x scr :center 0) (v/y scr :bottom 7 (+ 2 (edge scr))) foot {:align :center :font :small}])))))

;; ---- the demo: counts up with the odd step back, then resets

(defn demo
  [m cx]
  (let [beat (even? (quot (:now cx) 350))]
    (cond
      (:hold m) :click
      (:arm m) :click
      (> (:n m) (+ 8 (quot (:rand cx) 200))) :click
      (not beat) nil
      (< (:rand cx) 180) :k/sub
      :else :k/add)))

(defapp tally
  {:id :plisp/tally :name "Tally" :version 1 :demo-every 350
   :help {:lines ["TURN OR + -  COUNT" "CLICK TWICE  RESET" "SHIFT DEL  UNDO" "HOLD SHIFT  KEYS" "SHIFT 0  MUTE"] :theme :light}
   :keys {:wheel "count" [:add :sub] "count up, down" [:click :eq] "twice: reset" :del "after SHIFT: undo" :shift "hold: key map"}
   :screen :stretch
   :requires #{:display/at-least-128x32} :input #{:raw} :uses #{:sound}
   :store {:tally/n 64}}
  :init   init
  :update update-fn
  :view   draw
  :demo   demo
  :subs   subscriptions)
