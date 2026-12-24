(ns plisp.bits
  "Bits: a programmer's calculator. Type a Lisp line as in the Calculator, (and DEAD F0F0), and
  press =. In hex the right-hand keys type A to F: ( ) A B, x / C D, + - E F; SHIFT gives the
  operators back. SHIFT then 1 2 3 4: and, or, xor, not. The root key shifts left, SHIFT and it
  right. . changes the word (8, 16, 32 bits), SHIFT . is the remainder, SHIFT 6 signed. SHIFT =
  changes the base. Turn to walk the bits of the answer, click to flip one; SHIFT and a turn
  slides the whole word. C lights when a 1 falls off, V when the sign overflows. Hold SHIFT for
  the keys."
  (:require [plisp.app :refer [defapp]]
            [plisp.view :as v]))

(def map-ms 400)
(def words [8 16 32])
(def bases [:hex :dec :bin])
(def base-names {:hex "HEX" :dec "DEC" :bin "BIN"})
(def radix {:hex 16 :dec 10 :bin 2})

(defn- pow2 [n] (bit-shift-left 1 n))

;; ---- numbers as text and back

(def hex-digits "0123456789ABCDEF")

(defn to-text
  "n (0 or more) in base r, upper case."
  [n r]
  (if (zero? n)
    "0"
    (loop [n n out ""]
      (if (zero? n) out (recur (quot n r) (str (get hex-digits (rem n r)) out))))))

(defn- digit-value [c]
  (let [i (loop [i 0] (cond (= i 16) nil (= c (get hex-digits i)) i :else (recur (inc i))))] i))

(defn from-text
  "The number a word spells in base r, or nil."
  [s r]
  (when (pos? (count s))
    (loop [cs (seq s) n 0]
      (if cs
        (let [d (digit-value (first cs))]
          (when (and d (< d r) (< n (pow2 40))) (recur (next cs) (+ (* n r) d))))
        n))))

(defn signed-value
  "The unsigned word n read as two's complement."
  [n w]
  (if (>= n (pow2 (dec w))) (- n (pow2 w)) n))

(defn show
  "The answer n (an unsigned word) in the model's base and sign."
  [n m]
  (let [w (:word m)]
    (if (and (= :dec (:base m)) (:signed m))
      (str (signed-value n w))
      (to-text n (get radix (:base m))))))

;; ---- the evaluator: (op args...) in prefix, numbers in the base, every result one word

(defn tokens [s]
  (loop [cs (seq s) word "" out []]
    (let [flush (fn [out] (if (= word "") out (conj out word)))]
      (if (nil? cs)
        (flush out)
        (let [c (first cs)]
          (cond (or (= c \() (= c \))) (recur (next cs) "" (conj (flush out) (str c)))
                (= c \space) (recur (next cs) "" (flush out))
                :else (recur (next cs) (str word c) out)))))))

(defn- read-form
  "[form rest] from tokens; a missing ) is added."
  [ts]
  (let [t (first ts)]
    (cond (nil? t) [nil ts]
          (= t "(") (loop [ts (rest ts) items []]
                      (cond (empty? ts) [items ts]
                            (= ")" (first ts)) [items (rest ts)]
                            :else (let [[f more] (read-form ts)] (recur more (conj items f)))))
          :else [t (rest ts)])))

(def ops #{"+" "-" "*" "/" "rem" "and" "or" "xor" "not" "shl" "shr"})

(defn- mul-mod
  "a * b mod 2^w, for words a and b of up to 32 bits, without going past 2^48 on the way."
  [a b top]
  (mod (+ (* a (bit-and b 65535)) (* (mod (* a (bit-shift-right b 16)) top) 65536)) top))

(defn- arith
  "[n flags] of + - * / rem on words xs, one step at a time: :c when an unsigned step went past
  the word (not for / and rem), :v when a signed one did. / and rem divide as the sign says."
  [op xs w signed]
  (let [top (pow2 w)
        half (pow2 (dec w))
        sv (fn [x] (signed-value x w))
        out? (fn [s] (or (< s (- half)) (>= s half)))]
    (cond
      (and (= op "-") (= 1 (count xs)))
      (let [a (first xs)]
        [(mod (- a) top) (cond-> #{} (pos? a) (conj :c) (out? (- (sv a))) (conj :v))])
      (or (= op "/") (= op "rem"))
      (let [g (if (= op "/") quot rem)
            r (reduce (fn [p q] (g p q)) (map (if signed sv identity) xs))]
        [(mod r top) (if (and signed (out? r)) #{:v} #{})])
      :else
      (loop [acc (first xs) more (rest xs) fl #{}]
        (if (empty? more)
          [acc fl]
          (let [b (first more)
                [n c] (cond (= op "+") (let [r (+ acc b)] [(mod r top) (>= r top)])
                            (= op "-") (let [r (- acc b)] [(mod r top) (neg? r)])
                            :else [(mul-mod acc b top) (and (pos? acc) (> b (quot (dec top) acc)))])
                s (cond (= op "+") (+ (sv acc) (sv b)) (= op "-") (- (sv acc) (sv b)) :else (* (sv acc) (sv b)))]
            (recur n (rest more)
                   (cond-> fl (and c (not (and signed (= op "*")))) (conj :c) (out? s) (conj :v)))))))))

(defn- slide
  "[n lost?]: word a moved by d bits, left when d > 0; lost? when a 1 fell off."
  [a d w]
  (let [top (pow2 w)]
    (cond (>= (abs d) w) [0 (pos? a)]
          (pos? d) [(mod (bit-shift-left a d) top) (pos? (bit-shift-right a (- w d)))]
          :else (let [r (bit-shift-right a (- d))] [r (not= a (bit-shift-left r (- d)))]))))

(defn- apply-op
  "[n flags] of op on words xs (unsigned), or a string when it cannot be done."
  [op xs w signed]
  (let [a (first xs)
        n (count xs)
        top (pow2 w)
        by (fn [] (min w (if (= n 1) 1 (second xs))))]
    (cond
      (and (= op "not") (= n 1)) [(- top 1 a) #{}]
      (= op "not") "not takes one"
      (zero? n) (str op " needs a number")
      (and (or (= op "/") (= op "rem")) (some zero? (rest xs))) "divide by 0"
      (contains? #{"+" "-" "*" "/" "rem"} op) (arith op xs w signed)
      (= op "and") [(reduce bit-and xs) #{}]
      (= op "or") [(reduce bit-or xs) #{}]
      (= op "xor") [(reduce bit-xor xs) #{}]
      (= op "shl") (let [[r lost] (slide a (by) w)] [r (if lost #{:c} #{})])
      (= op "shr") [(bit-shift-right a (by)) #{}]
      :else (str op "?"))))

(defn- eval-form
  "[n flags] or a string (the error)."
  [f m]
  (let [w (:word m)]
    (cond
      (nil? f) "nothing to run"
      (string? f) (let [neg (and (= :dec (:base m)) (> (count f) 1) (= \- (first f)))
                        n (from-text (if neg (subs f 1) f) (get radix (:base m)))
                        top (pow2 w)]
                    (cond (nil? n) (str "what is " f "?")
                          neg [(mod (- n) top) (if (> n (pow2 (dec w))) #{:v} #{})]
                          :else [(mod n top) (if (>= n top) #{:c} #{})]))
      (empty? f) "()?"
      :else
      (let [op (first f)]
        (if (not (contains? ops op))
          (str (if (string? op) op "(") " is not an op")
          (let [args (loop [as (rest f) vs [] fl #{}]
                       (if (empty? as)
                         [vs fl]
                         (let [r (eval-form (first as) m)]
                           (if (string? r) r (recur (rest as) (conj vs (first r)) (into fl (second r)))))))]
            (if (string? args)
              args
              (let [r (apply-op op (first args) w (:signed m))]
                (if (string? r) r [(first r) (into (second args) (second r))])))))))))

(defn run-line
  "The typed line's [answer flags], or an error string."
  [s m]
  (eval-form (first (read-form (tokens s))) m))

;; ---- SHIFT: a press then a key is the shifted key; held, it shows the key map

(defn- shift-down [m now] (assoc m :sh {:at now :down true}))
(defn- shift-up [m now]
  (let [sh (:sh m)]
    (if (and sh (or (:used sh) (>= (- now (:at sh)) map-ms))) (assoc m :sh nil) (assoc m :sh (when sh {:at (:at sh) :down false})))))
(defn showing-map? [m]
  (let [sh (:sh m)] (boolean (and sh (:down sh) (>= (- (:now m) (:at sh)) map-ms)))))

;; ---- the model
;; :in the line, :ans the answer (an unsigned word), :flags #{:c :v}, :err, :done the line ran,
;; :cur the bit the wheel is on (nil until it turns), :n keys since the base changed (the demo's).

(defn init [cx]
  [{:base :hex :word 16 :signed false :in "" :ans 0 :flags #{} :err nil :done false :cur nil
    :sh nil :now (:now cx) :hold true :n 0} []])

(defn- type-text [m s]
  (let [in (if (:done m) "" (:in m))]
    (if (> (+ (count in) (count s)) 60) m (assoc m :in (str in s) :done false :err nil))))

(defn- run [m]
  (let [r (run-line (:in m) m)]
    (if (string? r)
      (assoc m :err r)
      (assoc m :ans (first r) :flags (second r) :err nil :done true :cur nil))))

(defn- next-of [xs x] (get xs (mod (inc (loop [i 0] (if (= x (get xs i)) i (recur (inc i))))) (count xs))))

(defn- set-word [m w]
  (assoc m :word w :ans (mod (:ans m) (pow2 w)) :cur nil))

(def hex-letters {:k/open "A" :k/close "B" :k/mul "C" :k/div "D" :k/add "E" :k/sub "F"})
(def op-keys {:k/open "(" :k/close ")" :k/mul "(* " :k/div "(/ " :k/add "(+ " :k/sub "(- "})
(def shift-ops {:k/d1 "(and " :k/d2 "(or " :k/d3 "(xor " :k/d4 "(not " :k/dot "(rem " :k/sqrt "(shr "})
(def digit-keys {:k/d0 0 :k/d1 1 :k/d2 2 :k/d3 3 :k/d4 4 :k/d5 5 :k/d6 6 :k/d7 7 :k/d8 8 :k/d9 9})

(defn press
  "A key, SHIFT before it or not."
  [m k shifted]
  (let [hex (= :hex (:base m))]
    (cond
      (and shifted (= k :k/eq)) (assoc m :base (next-of bases (:base m)) :in "" :done true :err nil :n 0)
      (and shifted (= k :k/d6)) (assoc m :signed (not (:signed m)))
      (and shifted (contains? shift-ops k)) (type-text m (get shift-ops k))
      (and shifted hex (contains? op-keys k)) (type-text m (get op-keys k))
      (and hex (contains? hex-letters k)) (type-text m (get hex-letters k))
      (contains? op-keys k) (type-text m (get op-keys k))
      (contains? digit-keys k) (if (< (get digit-keys k) (get radix (:base m))) (type-text m (str (get digit-keys k))) m)
      (= k :k/sqrt) (type-text m "(shl ")
      (= k :k/dot) (set-word m (next-of words (:word m)))
      (= k :k/spc) (type-text m " ")
      (= k :k/ans) (type-text m (to-text (:ans m) (get radix (:base m))))
      (= k :k/del) (assoc m :done false :err nil
                          :in (if (or (:done m) (empty? (:in m))) "" (subs (:in m) 0 (dec (count (:in m))))))
      (= k :k/eq) (run m)
      :else m)))

(defn turn
  "n detents: walk the bits (up is toward the top bit), or with SHIFT slide the whole word."
  [m n shifted]
  (let [w (:word m)]
    (if shifted
      (let [[n2 lost] (slide (:ans m) n w)]
        (assoc m :ans n2 :flags (if lost #{:c} #{}) :done true :in "" :err nil))
      (assoc m :cur (max 0 (min (dec w) (+ (if (:cur m) (:cur m) -1) n)))))))

(defn flip [m]
  (if (:cur m)
    (assoc m :ans (bit-xor (:ans m) (pow2 (:cur m))) :flags #{} :done true :in "" :err nil)
    (assoc m :cur 0)))

(defn update-fn
  "Handles one event. The first click only closes the instructions."
  [m ev cx]
  (let [now (:now cx)
        m (assoc m :now now)
        tag (first ev)
        k (second ev)
        shifted (boolean (:sh m))
        used (assoc m :sh (when (and (:sh m) (:down (:sh m))) (assoc (:sh m) :used true)))]
    (cond
      (= tag :app/resume) [(assoc m :hold true :sh nil) []]
      (and (= tag :key) (= k :k/shift)) [(update (shift-down m now) :n inc) []]
      (and (= tag :key/up) (= k :k/shift)) [(shift-up m now) []]
      (:hold m) [(if (or (= tag :key) (= tag :wheel/click) (= tag :wheel/turn)) (assoc m :hold false) m) []]
      (= tag :wheel/turn) [(turn used k shifted) []]
      (= tag :wheel/click) [(flip used) []]
      ;; keys Bits does not use
      (and (= tag :key) (or (= k :k/mr) (= k :k/mplus))) [used []]
      (= tag :key) [(press (update used :n inc) k shifted) []]
      :else [m []])))

(defn subscriptions [m]
  (let [sh (:sh m)]
    (if (and sh (:down sh) (not (showing-map? m))) {:timer (+ (:at sh) map-ms)} {})))

;; ---- drawing

(def key-map
  ["( ) x / + -  A TO F" "S1 AND S2 OR S3 XOR" "S4 NOT  ROOT SHL" "S ROOT SHR  S. REM"
   ". WORD  S6 SIGNED" "= RUN  S= BASE"])

(defn- edge
  "Dots kept clear at the top and the sides: none at 128 x 64 (the title sits on row 0), 3 once the screen
  is the 200 x 120 panel's size."
  [scr]
  (if (>= (:h scr) v/min-h) 3 0))

(defn- draw-map [scr]
  (let [x0 (max 1 (v/x scr :center (dec (* 6 (apply max (map count key-map))))))]
    (into [[:clear] [:fill (edge scr) (edge scr) (- (:w scr) (* 2 (edge scr))) 9]
           [:text (v/x scr :center 0) (inc (edge scr)) "KEYS  S = SHIFT" {:align :center :ink :white :font :small}]]
          (map-indexed (fn [i s] [:text x0 (+ 11 (edge scr) (* 8 i)) s {:font :small}]) key-map))))

(defn- row
  "The y of a line laid out at `y` on 128 x 64, spread over the screen's height."
  [scr y]
  (v/part (:h scr) y 64))

(defn- bit-rows
  "The answer in binary, 16 bits a row in groups of 4, top bit first, with the cursor, the rows'
  right ends at `right`. The small font is 6 px a character (5 and a gap)."
  [m right y]
  (let [w (:word m)
        b (to-text (:ans m) 2)
        b (str (apply str (repeat (- w (count b)) "0")) b)
        rows (quot (+ w 15) 16)]
    (loop [r 0 out []]
      (if (= r rows)
        out
        (let [bits (subs b (* r 16) (min w (* (inc r) 16)))
              text (apply str (map-indexed (fn [i c] (if (and (pos? i) (zero? (rem i 4))) (str " " c) (str c))) bits))
              yy (+ y (* 8 r))
              x0 (- right (* 6 (count text)) -2)
              out (conj out [:text x0 yy text {:font :small}])
              cur (:cur m)
              ;; the cursor: bit `cur` counts from the right; the last row holds bits 15 to 0
              in-row (when cur (- cur (* 16 (- rows 1 r))))]
          (recur (inc r)
                 (if (and cur (<= 0 in-row) (< in-row (count bits)))
                   (let [x (+ x0 (* 6 (- (count text) 1 in-row (quot in-row 4))))]
                     (conj out [:invert (dec x) (dec yy) 6 9]))
                   out)))))))

(defn draw [m scr]
  (if (showing-map? m)
    (draw-map scr)
    (let [in (:in m)
          e (edge scr)
          most (quot (- (:w scr) (* 2 e)) 6)
          line (if (> (count in) most) (subs in (- (count in) most)) in)
          right (v/x scr :right 0 (max 1 e))
          flags (str (if (contains? (:flags m) :c) "C " "") (if (contains? (:flags m) :v) "V" ""))
          head (str (get base-names (:base m)) " " (:word m) (if (:signed m) " +-" "")
                    (if (:sh m) "  SHIFT" ""))
          other (if (= :dec (:base m))
                  (str "H " (to-text (:ans m) 16))
                  (str "D " (if (:signed m) (signed-value (:ans m) (:word m)) (:ans m))))
          answer (cond (:hold m) "click to go on" (:err m) (:err m) :else (show (:ans m) m))
          ;; too long for the width: an error keeps its start, a number its low end after a <
          answer (cond (<= (count answer) most) answer
                       (:err m) (subs answer 0 most)
                       :else (str "<" (subs answer (- (count answer) (dec most)))))]
      (-> [[:clear]
           [:text e e head {:font :small}]
           [:text right e flags {:font :small :align :right}]
           [:text e (+ e (row scr 9)) line]
           [:text right (+ e (row scr 21)) answer {:align :right}]
           [:text e (+ e (row scr 33)) other {:font :small}]
           [:text e (v/y scr :bottom 7 e) (if (:cur m) (str "bit " (:cur m)) "SHIFT: keys") {:font :small}]]
          (into (bit-rows m right (+ e (row scr (if (= 32 (:word m)) 41 47)))))))))

;; ---- the demo: one line in each base, then the next base

(def scripts
  {:hex [:k/shift :k/d1 :k/div :k/add :k/open :k/div :k/spc :k/sub :k/d0 :k/sub :k/d0 :k/eq]
   :dec [:k/add :k/d2 :k/d0 :k/d0 :k/spc :k/d1 :k/d0 :k/d0 :k/eq]
   :bin [:k/sqrt :k/d1 :k/d0 :k/d1 :k/d1 :k/spc :k/d1 :k/d1 :k/eq]})

(defn demo
  [m cx]
  (let [beat (even? (quot (:now cx) 300))
        s (get scripts (:base m))
        i (:n m)]
    (cond
      (:hold m) :click
      (not beat) nil
      (< i (count s)) (get s i)
      (even? (- i (count s))) :k/shift
      :else :k/eq)))

(defapp bits
  {:id :plisp/bits :name "Bits" :version 1 :demo-every 300
   :help {:lines ["(and DEAD F0F0) =" "HEX: RIGHT KEYS A-F" "SHIFT =  BASE" "TURN, CLICK  A BIT" "HOLD SHIFT  KEYS"] :theme :light}
   :keys {[:d0 :d1 :d2 :d3 :d4 :d5 :d6 :d7 :d8 :d9] "digits; and, or, xor" [:open :close :mul :div :add :sub] "ops; A to F in hex"
          :sqrt "shift left, right" :dot "word size, rem" :spc "space" :ans "last answer" :eq "run; SHIFT: base"
          :del "back" :wheel "walk the bits" :click "flip a bit" :shift "hold: key map"}
   :screen :stretch
   :requires #{:display/at-least-128x32} :input #{:raw}}
  :init   init
  :update update-fn
  :view   draw
  :demo   demo
  :subs   subscriptions)
