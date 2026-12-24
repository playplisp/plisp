(ns plisp.converter
  "Converter: mm and in, m and ft, km and mi, F and C, ml and cups, wire gauge. Type a number;
  the answer shows as you type. Turn, or ( and ), for another pair; SPC swaps the sides; M+ makes
  this side the one it starts on. Click keeps the answer: turn up right after for the ones you
  kept. It remembers the pair, the side and the list."
  (:require [plisp.app :refer [defapp]]
            [plisp.view :as v]))

(def one 10000)
(def map-ms 400)
(def log-size 20)

;; Metric in one imperial, as num/den; F/C and AWG are their own.
(def pairs
  [{:imp "in" :met "mm" :num 254 :den 10}
   {:imp "ft" :met "m" :num 3048 :den 10000}
   {:imp "mi" :met "km" :num 1609344 :den 1000000}
   {:imp "F" :met "C" :temp true}
   {:imp "cups" :met "ml" :num 236588 :den 1000}
   {:imp "AWG" :met "mm" :awg true}])

;; AWG 0 to 40: the diameter and the area, in 1/10000 mm and 1/10000 mm2.
(def awg-d
  [82515 73481 65437 58273 51894 46213 41154 36649 32636 29064 25882 23048 20525 18278 16277 14495
   12908 11495 10237 9116 8118 7229 6438 5733 5106 4547 4049 3606 3211 2859 2546 2268 2019 1798 1601
   1426 1270 1131 1007 897 799])

(def awg-a
  [534751 424077 336308 266705 211506 167732 133018 105488 83656 66342 52612 41723 33088 26240
   20809 16502 13087 10378 8230 6527 5176 4105 3255 2582 2047 1624 1288 1021 810 642 509 404 320 254
   201 160 127 100 80 63 50])


(defn- div-round
  "a / b rounded half away from zero; b > 0."
  [a b]
  (if (neg? a) (- (quot (+ (* 2 (- a)) b) (* 2 b))) (quot (+ (* 2 a) b) (* 2 b))))

(defn parse
  "Typed text (\"12.5\", \"-3\", \".25\") as 1/10000s, or nil for nothing typed."
  [s]
  (let [neg (and (pos? (count s)) (= \- (first s)))
        s (if neg (subs s 1) s)
        parts (loop [cs (seq s) whole 0 frac 0 places nil]
                (if cs
                  (let [c (first cs)]
                    (cond (= c \.) (recur (next cs) whole frac (or places 0))
                          places (recur (next cs) whole (+ (* frac 10) (- (int c) 48)) (inc places))
                          :else (recur (next cs) (+ (* whole 10) (- (int c) 48)) frac places)))
                  [whole frac (or places 0)]))
        [whole frac places] parts
        q (+ (* whole one) (* frac (quot one (reduce * 1 (repeat places 10)))))]
    (cond (or (= s "") (= s ".")) nil
          neg (- q)
          :else q)))

(defn- gauge
  "1/10000 mm as the nearest AWG, or nil when it is not between 0 and 40."
  [q]
  (when (and (<= 700 q) (<= q 90000))
    (loop [g 0 best 0]
      (if (= g 41)
        best
        (recur (inc g) (if (< (abs (- q (get awg-d g))) (abs (- q (get awg-d best)))) g best))))))

(defn convert
  "q 1/10000s on one side as the other side: a number of 1/10000s, or for AWG {:d :a} or a gauge;
  nil when there is no answer."
  [p imp? q]
  (cond
    (nil? q) nil
    (:temp p) (if imp? (div-round (* (- q (* 32 one)) 5) 9) (+ (div-round (* q 9) 5) (* 32 one)))
    (:awg p) (if imp?
               (when (and (zero? (rem q one)) (<= 0 q) (<= q (* 40 one)))
                 (let [g (quot q one)] {:d (get awg-d g) :a (get awg-a g)}))
               (gauge q))
    imp? (div-round (* q (:num p)) (:den p))
    :else (div-round (* q (:den p)) (:num p))))

(defn number-text
  "1/10000s as text: 4 places under 10, 2 under 1000, 1 above, no end zeros."
  [q]
  (let [neg (neg? q)
        a (abs q)
        keep (cond (< a (* 10 one)) 4 (< a (* 1000 one)) 2 :else 1)
        unit (reduce * 1 (repeat (- 4 keep) 10))
        a (* unit (div-round a unit))
        whole (quot a one)
        frac (str (+ one (rem a one)))
        frac (loop [f (subs frac 1 (inc keep))]
               (if (and (pos? (count f)) (= \0 (last f))) (recur (subs f 0 (dec (count f)))) f))]
    (str (if (and neg (pos? a)) "-" "") whole (if (= "" frac) "" (str "." frac)))))

(defn answer-text
  "The answer to show, with its unit."
  [p imp? q]
  (let [r (convert p imp? q)]
    (cond (nil? q) ""
          (nil? r) (if (:awg p) (if imp? "AWG 0 to 40" "0.07 to 9 mm") "")
          (map? r) (str (number-text (:d r)) " mm " (number-text (:a r)) " mm2")
          (:awg p) (str "AWG " r)
          :else (str (number-text r) " " (if imp? (:met p) (:imp p))))))

(defn- from-unit [p imp?] (if imp? (:imp p) (:met p)))


(defn- shift-down [m now] (assoc m :sh {:at now}))
(defn showing-map? [m]
  (let [sh (:sh m)] (boolean (and sh (>= (- (:now m) (:at sh)) map-ms)))))

;; :sel the pair, :imp? typing on the imperial side, :start the side it starts on,
;; :in the typed text, :log the kept ones [sel imp? q], :at the one looked at, :kept just kept.

(defn- prefs [m] [:store/put :converter/prefs {:v 1 :sel (:sel m) :imp (:start m)}])

(defn- good-entry? [e]
  (and (vector? e) (= 3 (count e)) (integer? (first e)) (< -1 (first e) (count pairs))
       (boolean? (second e)) (integer? (last e)) (<= (abs (last e)) 9999999999)))

(defn init [cx]
  (let [p (get-in cx [:saved :converter/prefs])
        p (if (and (map? p) (= 1 (:v p)) (integer? (:sel p)) (< -1 (:sel p) (count pairs)) (boolean? (:imp p)))
            p {:sel 0 :imp true})
        l (get-in cx [:saved :converter/log])
        log (if (and (map? l) (= 1 (:v l)) (vector? (:log l))) (filterv good-entry? (:log l)) [])]
    [{:sel (:sel p) :imp? (:imp p) :start (:imp p) :in "" :log log :at nil :kept false
      :sh nil :now (:now cx) :hold true} []]))

(defn- pick [m d]
  (assoc m :sel (mod (+ (:sel m) d) (count pairs)) :kept false :at nil))

(defn- type-char [m c]
  (let [in (:in m)
        digits (count (filter (fn [x] (and (not= x \.) (not= x \-))) in))
        dot (some (fn [x] (= x \.)) in)
        places (if dot (- (count in) 1 (loop [i 0] (if (= \. (get in i)) i (recur (inc i))))) 0)]
    (cond (and (= c \.) dot) m
          (and (not= c \.) (or (>= digits 10) (and dot (>= places 4)) (and (not dot) (>= digits 6)))) m
          :else (assoc m :in (str in c)))))

(defn keep-answer [m]
  (let [q (parse (:in m))]
    (if (nil? (convert (get pairs (:sel m)) (:imp? m) q))
      [m []]
      (let [log (conj (:log m) [(:sel m) (:imp? m) q])
            log (if (> (count log) log-size) (vec (rest log)) log)]
        [(assoc m :log log :kept true :at nil) [[:store/put :converter/log {:v 1 :log log}]]]))))

(defn- browse
  "n detents up from the newest kept one; past the newest, back to typing."
  [m n]
  (let [end (count (:log m))
        at (- (if (:at m) (:at m) end) n)]
    (cond (zero? end) m
          (>= at end) (assoc m :at nil :kept false)
          :else (assoc m :at (max 0 at)))))

(defn- load-entry [m]
  (let [[sel imp? q] (get (:log m) (:at m))]
    (assoc m :sel sel :imp? imp? :in (if (neg? q) (str "-" (number-text (- q))) (number-text q)) :at nil :kept false)))

(def digit-chars {:k/d0 \0 :k/d1 \1 :k/d2 \2 :k/d3 \3 :k/d4 \4 :k/d5 \5 :k/d6 \6 :k/d7 \7 :k/d8 \8 :k/d9 \9 :k/dot \.})

(defn- key-action [m k]
  (let [fresh (if (:kept m) (assoc m :in "" :kept false) m)
        m (assoc m :at nil)]
    (cond
      (contains? digit-chars k) [(type-char (assoc fresh :at nil) (get digit-chars k)) []]
      (= k :k/del) [(assoc m :kept false :in (if (empty? (:in m)) "" (subs (:in m) 0 (dec (count (:in m)))))) []]
      (= k :k/sub) [(assoc m :kept false :in (if (= \- (first (:in m))) (subs (:in m) 1) (str "-" (:in m)))) []]
      (= k :k/spc) [(assoc m :imp? (not (:imp? m)) :kept false) []]
      (= k :k/mplus) (let [m (assoc m :start (:imp? m))] [m [(prefs m)]])
      (= k :k/open) [(pick m -1) []]
      (= k :k/close) [(pick m 1) []]
      (= k :k/eq) (keep-answer m)
      :else [m []])))

(defn update-fn
  "Handles one event. The first click only closes the instructions."
  [m ev cx]
  (let [now (:now cx)
        m (assoc m :now now)
        tag (first ev)
        k (second ev)
        go (assoc m :hold false)]
    (cond
      (= tag :app/resume) [(assoc m :hold true :sh nil) []]
      (= tag :app/suspend) [m [(prefs m)]]
      (and (= tag :key) (= k :k/shift)) [(shift-down m now) []]
      (and (= tag :key/up) (= k :k/shift)) [(assoc m :sh nil) []]
      (:hold m) [(if (or (= tag :key) (= tag :wheel/click) (= tag :wheel/turn)) go m) []]
      (= tag :wheel/turn) [(if (or (:kept m) (:at m)) (browse m k) (pick m (- k))) []]
      (= tag :wheel/click) (if (:at m) [(load-entry m) []] (keep-answer m))
      (= tag :key) (key-action m k)
      :else [m []])))

(defn subscriptions [m]
  (let [sh (:sh m)]
    (if (and sh (not (showing-map? m))) {:timer (+ (:at sh) map-ms)} {})))


(def key-map
  ["0-9 .  TYPE  -  SIGN" "TURN ( )  OTHER PAIR" "SPC  SWAP SIDES" "M+  START THIS SIDE"
   "CLICK KEEP, UP: LIST" "DEL  BACK"])

(defn- ed [s] (if (>= (:h s) v/min-h) 3 0))

(defn- draw-map [scr]
  (into [[:clear] [:fill (ed scr) (ed scr) (- (:w scr) (* 2 (ed scr))) 11] [:text (quot (:w scr) 2) (inc (ed scr)) "KEYS" {:align :center :ink :white}]]
        (map-indexed (fn [i s] [:text (inc (ed scr)) (+ 13 (ed scr) (* 8 i)) s {:font :small}]) key-map)))

(defn draw [m scr]
  (if (showing-map? m)
    (draw-map scr)
    (let [looking (:at m)
          [sel imp? q] (if looking (get (:log m) (:at m)) [(:sel m) (:imp? m) (parse (:in m))])
          p (get pairs sel)
          top (str (from-unit p imp?) " > " (from-unit p (not imp?)))
          typed (if looking (if (nil? q) "" (number-text q)) (if (= "" (:in m)) "0" (:in m)))
          foot (cond (:hold m) "click to go on"
                     looking (str "kept " (inc (:at m)) "/" (count (:log m)) ": click uses")
                     (:kept m) "kept: turn up = list"
                     :else "hold SHIFT for keys")
          mid (v/x scr :center 0)
          e (ed scr)
          right (v/x scr :right 0 (max 1 e))
          foot-y (v/y scr :bottom 7 (+ 2 e))
          y1 (+ e (quot (- foot-y 23 e) 2))]
      (cond-> [[:clear]
               [:text (max 1 e) e (str (inc sel) "/" (count pairs)) {:font :small}]
               [:text mid e top {:align :center}]
               [:line e (+ 11 e) (- (:w scr) 1 e) (+ 11 e)]
               [:text right y1 (str typed " " (from-unit p imp?)) {:align :right}]
               [:text right (+ y1 16) (answer-text p imp? q) {:align :right}]
               [:text mid foot-y foot {:align :center :font :small}]]
        (and (not looking) (= imp? (:start m))) (conj [:text right e "M+" {:font :small :align :right}])
        (or (:kept m) looking) (conj [:invert e (+ y1 14) (- (:w scr) e e) 13])))))

(defn demo
  [m cx]
  (let [beat (even? (quot (:now cx) 500))
        r (:rand cx)]
    (cond
      (:hold m) :click
      (not beat) nil
      (:kept m) (if (< r 200) :k/spc :k/close)
      (< (count (:in m)) (if (= 5 (:sel m)) 1 3)) (get [:k/d1 :k/d2 :k/d3 :k/d4 :k/d5 :k/d6 :k/d7 :k/d8 :k/d9 :k/d2] (quot r 100))
      (nil? (convert (get pairs (:sel m)) (:imp? m) (parse (:in m)))) :k/del
      :else :k/eq)))

(defapp converter
  {:id :plisp/converter :name "Converter" :version 1 :demo-every 500
   :help {:lines ["TYPE A NUMBER" "TURN  ANOTHER PAIR" "SPC  SWAP SIDES" "CLICK  KEEP IT" "HOLD SHIFT  KEYS"] :theme :light}
   :keys {[:d0 :d1 :d2 :d3 :d4 :d5 :d6 :d7 :d8 :d9 :dot] "type a number" :wheel "another pair, list"
          [:open :close] "another pair" :spc "swap sides" :mplus "start on this side" :click "keep, use"
          :eq "keep" :sub "minus" :del "back" :shift "hold: key map"}
   :screen :stretch
   :requires #{:display/at-least-128x32} :input #{:raw}
   :store {:converter/prefs 64 :converter/log 1024}}
  :init   init
  :update update-fn
  :view   draw
  :demo   demo
  :subs   subscriptions)
