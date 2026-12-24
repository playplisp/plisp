(ns plisp.rpn
  "Calc RPN: a remix of the Calculator that works like an RPN calculator. Type 3, ENTER (the =
  key), 4, then + to read 7: numbers go on a stack of four, X Y Z T, and an operation takes them
  from there, so you never need brackets. ( swaps X and Y, ) rolls the stack, SHIFT = drops X and
  ANS brings back the last X. DEL takes back a digit or clears X; SHIFT then DEL clears the stack.
  The numbers are exact, so 0.1 + 0.2 is 0.3. Hold SHIFT for the key map."
  (:require [plisp.app :refer [defapp]]
            [plisp.view :as v]))

(def map-ms 400)
(def most-digits 12)

;; ---- exact numbers and their text

(defn- pow10 [n] (loop [i 0 a 1] (if (< i n) (recur (inc i) (*' a 10)) a)))
(def fine (pow10 40))
(def huge (pow10 100))

(defn- num-of [q] (if (ratio? q) (numerator q) q))
(defn- den-of [q] (if (ratio? q) (denominator q) 1))

(defn- round-div
  "n / d rounded to a whole number, halves away from zero (d above 0)."
  [n d]
  (let [r (quot (+' (*' 2 (abs n)) d) (*' 2 d))] (if (neg? n) (-' r) r)))

(defn- tidy
  "q kept to 40 decimal places, or nil when it is too big to show."
  [q]
  (when q
    (let [q (if (> (den-of q) fine) (/ (round-div (*' (num-of q) fine) (den-of q)) fine) q)]
      (when (< (abs q) huge) q))))

(defn- digits->int [s] (reduce (fn [a ch] (+' (*' a 10) (- (int ch) 48))) 0 s))

(defn- index-of [s ch] (loop [i 0] (cond (= i (count s)) nil (= ch (nth s i)) i :else (recur (inc i)))))

(defn- drop-zeros [s] (loop [s s] (if (and (pos? (count s)) (= \0 (nth s (dec (count s))))) (recur (subs s 0 (dec (count s)))) s)))

(defn entry->q
  "The number a typed entry such as \"-12.5\" stands for."
  [s]
  (let [neg (= \- (first s))
        s (if neg (subs s 1) s)
        d (index-of s \.)
        q (if d
            (+' (digits->int (subs s 0 d)) (/ (digits->int (subs s (inc d))) (pow10 (- (count s) d 1))))
            (digits->int s))]
    (if neg (-' q) q)))

(defn- sci
  "a (above 0) as a mantissa and a power of ten: 1.5E20."
  [a]
  (let [e (if (>= a 1)
            (dec (count (str (quot (num-of a) (den-of a)))))
            (loop [e -1] (if (>= (*' a (pow10 (- e))) 1) e (recur (dec e)))))
        m (if (neg? e) (*' a (pow10 (- e))) (/ a (pow10 e)))
        n (round-div (*' (num-of m) (pow10 11)) (den-of m))
        [n e] (if (>= n (pow10 12)) [(quot n 10) (inc e)] [n e])
        s (str n)
        f (drop-zeros (subs s 1))]
    (str (subs s 0 1) (if (= "" f) "" (str "." f)) "E" e)))

(defn fmt
  "q as the calculator shows it: up to 12 digits, else as a power of ten."
  [q]
  (let [neg (neg? q) a (abs q)
        ip (quot (num-of a) (den-of a))
        k (if (zero? ip) 0 (count (str ip)))
        p (- most-digits k)
        n (when (>= p 0) (round-div (*' (num-of a) (pow10 p)) (den-of a)))
        ;; rounding up can carry into a new digit: 9999.9999999999 is 10000
        [n p] (if (and n (pos? ip) (pos? p) (> (count (str n)) most-digits)) [(quot n 10) (dec p)] [n p])
        sign (if neg "-" "")]
    (cond
      (zero? a) "0"
      (or (nil? n) (> (count (str n)) (if (zero? ip) (inc most-digits) most-digits)) (< a (/ 1 100000))) (str sign (sci a))
      :else (let [s (str n)
                  s (if (<= (count s) p) (str (apply str (repeat (- (inc p) (count s)) "0")) s) s)
                  w (subs s 0 (- (count s) p))
                  f (drop-zeros (subs s (- (count s) p)))]
              (if (and (= "0" w) (= "" f)) "0" (str sign w (if (= "" f) "" (str "." f))))))))

(defn- round-to
  "q to 15 decimal places, small enough to save."
  [q]
  (let [p (pow10 15)] (/ (round-div (*' (num-of q) p) (den-of q)) p)))

(defn- q->s [q] (str (num-of q) "/" (den-of q)))
(defn- s->q [s]
  (let [i (index-of s \/)]
    (when i (/ (entry->q (subs s 0 i)) (max 1 (entry->q (subs s (inc i))))))))

(defn- tail
  "The end of s in `cols` cells, with « when the start is cut."
  [s cols]
  (if (<= (count s) cols) s (str "«" (subs s (- (count s) (dec cols))))))

(defn- isqrt [n]
  (if (< n 2) n
      (loop [x (pow10 (quot (inc (count (str n))) 2))]
        (let [y (quot (+' x (quot n x)) 2)] (if (>= y x) x (recur y))))))

(defn root
  "The square root of q, exact when it can be, else to 16 places; nil below 0."
  [q]
  (when-not (neg? q)
    (let [n (num-of q) d (den-of q) rn (isqrt n) rd (isqrt d)]
      (if (and (= n (*' rn rn)) (= d (*' rd rd)))
        (/ rn rd)
        (/ (isqrt (quot (*' n (pow10 32)) d)) (pow10 16))))))

(defn- power [a b]
  (cond
    (and (ratio? b) (= 2 (denominator b))) (when-let [r (root a)] (power r (numerator b)))
    (or (not (integer? b)) (> (abs b) 999)) nil
    ;; a negative power is a positive power of 1/a, so small partial results never lose digits
    (neg? b) (when-not (zero? a) (power (/ 1 a) (-' b)))
    :else (let [r (loop [base a e (abs b) r 1]
                    (cond (nil? r) nil
                          (zero? e) r
                          (nil? base) nil
                          :else (recur (when (> e 1) (tidy (*' base base))) (quot e 2)
                                       (if (odd? e) (tidy (*' r base)) r))))]
            r)))


;; ---- the stack: X is on show, Y Z T above it

(def zero-stack {:x 0 :y 0 :z 0 :t 0 :entry nil :lift true :err false})

(defn- x-of [m] (if (:entry m) (entry->q (:entry m)) (:x m)))

(defn- settle "The number being typed becomes X." [m] (assoc m :x (x-of m) :entry nil))

(defn- push "Everything moves up one; T falls off the top." [m] (assoc m :t (:z m) :z (:y m) :y (:x m)))

(defn- fall "Y Z T move down one; T stays as it was." [m] (assoc m :y (:z m) :z (:t m)))

(defn- save [m]
  (let [s (fn [q] (let [a (q->s q)] (if (> (count a) 60) (q->s (round-to q)) a)))]
    [:store/put :rpn/s {:v 1 :x (s (:x m)) :y (s (:y m)) :z (s (:z m)) :t (s (:t m))
                        :last (s (:last m)) :mem (s (:mem m))}]))

(defn init [cx]
  (let [s (get-in cx [:saved :rpn/s])
        s (when (and (map? s) (= 1 (:v s))) s)
        q (fn [k] (or (when (string? (get s k)) (tidy (s->q (get s k)))) 0))]
    [(merge zero-stack {:x (q :x) :y (q :y) :z (q :z) :t (q :t) :last (q :last) :mem (q :mem)
                        :sh nil :now (:now cx) :n 0})
     []]))

(defn- type-char [m ch]
  (let [m (if (:entry m) m (assoc (if (:lift m) (push m) m) :entry "" :lift true))
        e (:entry m)
        neg (= \- (first e))
        body (if neg (subs e 1) e)
        digits (count (remove #(= \. %) body))]
    (cond
      (= ch \.) (if (index-of body \.) m (assoc m :entry (str e (if (= "" body) "0." "."))))
      (>= digits most-digits) m
      (= "0" body) (assoc m :entry (str (if neg "-" "") ch))
      :else (assoc m :entry (str e ch)))))

(defn- fail [m] (assoc m :err true))

(defn- binary
  "f of Y and X replaces them both."
  [m f]
  (let [m (settle m) r (tidy (f (:y m) (:x m)))]
    (if r (assoc (fall m) :x r :last (:x m) :lift true) (fail m))))

(defn- unary [m f]
  (let [m (settle m) r (tidy (f (:x m)))]
    (if r (assoc m :x r :last (:x m) :lift true) (fail m))))

(defn- recall
  "A number on X, as if typed: it lifts the stack."
  [m q]
  (let [m (settle m)] (assoc (if (:lift m) (push m) m) :x q :lift true)))

(defn- enter [m] (let [m (settle m)] (assoc (push m) :lift false)))

(defn- del [m]
  (let [e (:entry m) body (when e (if (= \- (first e)) (subs e 1) e))]
    (if (and e (> (count body) 1))
      (assoc m :entry (subs e 0 (dec (count e))))
      (assoc m :entry nil :x 0 :lift false))))

(defn- sign [m]
  (if-let [e (:entry m)]
    (assoc m :entry (if (= \- (first e)) (subs e 1) (str "-" e)))
    (assoc m :x (-' (:x m)))))

(defn- roll-down [m] (let [m (settle m)] (assoc m :x (:y m) :y (:z m) :z (:t m) :t (:x m) :lift true)))
(defn- roll-up [m] (let [m (settle m)] (assoc m :x (:t m) :t (:z m) :z (:y m) :y (:x m) :lift true)))

(defn- roll [m n] (if (zero? n) m (if (neg? n) (recur (roll-down m) (inc n)) (recur (roll-up m) (dec n)))))

(defn- memory [m f]
  (let [m (settle m) r (tidy (f (:mem m) (:x m)))] (if r (assoc m :mem r :lift true) (fail m))))

;; ---- keys

(defn- shift-down [m now] (assoc m :sh {:at now :down true}))

(defn- shift-up [m now]
  (let [sh (:sh m)]
    (if (and sh (or (:used sh) (>= (- now (:at sh)) map-ms))) (assoc m :sh nil) (assoc m :sh (when sh {:at (:at sh) :down false})))))

(defn showing-map? [m]
  (let [sh (:sh m)] (boolean (and sh (:down sh) (>= (- (:now m) (:at sh)) map-ms)))))

(def digit-chars {:k/d0 \0 :k/d1 \1 :k/d2 \2 :k/d3 \3 :k/d4 \4 :k/d5 \5 :k/d6 \6 :k/d7 \7 :k/d8 \8 :k/d9 \9 :k/dot \.})

(defn- key-action [m k shifted]
  (let [m (assoc m :err false)]
    (cond
      (and shifted (= k :k/del)) (merge m zero-stack)
      (and shifted (= k :k/eq)) (assoc (fall (settle m)) :x (:y m) :lift true)
      (and shifted (= k :k/close)) (roll-up m)
      (and shifted (= k :k/mr)) (assoc (settle m) :mem 0 :lift true)
      (and shifted (= k :k/mplus)) (memory m -')
      (and shifted (= k :k/sqrt)) (unary m #(*' % %))
      (and shifted (= k :k/mul)) (binary m power)
      (and shifted (= k :k/div)) (let [m (settle m) r (tidy (/ (*' (:y m) (:x m)) 100))]
                                   (if r (assoc m :x r :last (:x m) :lift true) (fail m)))
      (and shifted (= k :k/sub)) (sign m)
      shifted m
      (digit-chars k) (type-char m (digit-chars k))
      (= k :k/add) (binary m +')
      (= k :k/sub) (binary m -')
      (= k :k/mul) (binary m *')
      (= k :k/div) (binary m (fn [a b] (when-not (zero? b) (/ a b))))
      (= k :k/eq) (enter m)
      (= k :k/open) (let [m (settle m)] (assoc m :x (:y m) :y (:x m) :lift true))
      (= k :k/close) (roll-down m)
      (= k :k/del) (del m)
      (= k :k/spc) (sign m)
      (= k :k/sqrt) (unary m root)
      (= k :k/mr) (recall m (:mem m))
      (= k :k/mplus) (memory m +')
      (= k :k/ans) (recall m (:last m))
      :else m)))

(defn- saving
  "[m effects]: the save when the stack, LASTx or the memory changed."
  [before m]
  (let [ks [:x :y :z :t :last :mem]]
    [m (if (and (nil? (:entry m)) (not= (select-keys before ks) (select-keys m ks))) [(save m)] [])]))

(defn update-fn
  "Handles one event."
  [m ev cx]
  (let [now (:now cx)
        m (assoc m :now now)
        tag (first ev)
        k (second ev)]
    (cond
      (= tag :app/resume) [(assoc m :sh nil) []]
      (and (= tag :key) (= k :k/shift)) [(shift-down (update m :n inc) now) []]
      (and (= tag :key/up) (= k :k/shift)) [(shift-up m now) []]
      (= tag :wheel/turn) (saving m (roll (assoc m :err false) k))
      (= tag :wheel/click) (saving m (enter (assoc m :err false)))
      (= tag :key)
      (let [shifted (:sh m)
            m2 (assoc m :sh (when (and shifted (:down shifted)) (assoc shifted :used true)) :n (inc (:n m)))]
        (saving m (key-action m2 k (some? shifted))))
      :else [m []])))

(defn subscriptions [m]
  (let [sh (:sh m)]
    (if (and sh (:down sh) (not (showing-map? m))) {:timer (+ (:at sh) map-ms)} {})))

;; ---- drawing: the Calculator's layout, Y Z T above, X on the bottom right

(defn shown
  "The text of one register, :x :y :z or :t."
  [m k]
  (cond (and (= k :x) (:err m)) "Error"
        (and (= k :x) (:entry m)) (if (= "" (:entry m)) "0" (:entry m))
        :else (fmt (get m k))))

(defn status [m]
  (apply str (interpose " " (remove nil? [(when (:sh m) "S") (when-not (zero? (:mem m)) "M")]))))

(def key-map
  ["=  ENTER   ( SWAP" ")  ROLL    SHIFT ) UP" "SHIFT =  DROP" "ANS  LAST X" "SPC  SIGN  SHIFT / %"
   "SHIFT *  Y TO THE X" "DEL  BACK  SHIFT: CLEAR"])

(defn- draw-map [scr]
  (let [tall (>= (:h scr) v/min-h)
        e (if tall 3 0)
        pitch (if tall 12 7)
        x0 (v/x scr :center (v/text-w (apply max-key count key-map) :small))]
    (into [[:clear] [:fill e e (- (:w scr) e e) 11] [:text (v/x scr :center 0) (+ 2 e) "KEYS" {:align :center :ink :white :font :small}]]
          (map-indexed (fn [i s] [:text x0 (+ 13 e (* pitch i)) s {:font :small}]) key-map))))

(defn draw [m scr]
  (if (showing-map? m)
    (draw-map scr)
    (let [w (:w scr) h (:h scr)
          cols (min 64 (quot w 6))
          y2 (- h 11)
          rows [[:t (- h 44)] [:z (- h 33)] [:y (- h 22)]]
          xs (tail (shown m :x) (- cols 2))]
      (-> [[:clear] [:text 0 1 (status m) {:font :small}]]
          (into (mapcat (fn [[k y]]
                          [[:text 0 (+ y 2) ({:t "T" :z "Z" :y "Y"} k) {:font :small}]
                           [:text (dec w) y (tail (shown m k) (- cols 2)) {:align :right}]])
                        rows))
          (conj [:text 0 (+ y2 2) "X" {:font :small}]
                [:text (dec w) y2 xs {:align :right}])
          (cond-> (:entry m) (conj [:fill (- w 5) (+ y2 10) 5 1]))))))

;; ---- the demo: 12 + 7 × 3 the RPN way, then a power and a root

(def script
  [:k/d1 :k/d2 :k/eq :k/d7 :k/eq :k/d3 :k/mul :k/add
   :k/d3 :k/d5 :k/eq :k/shift :k/sqrt :k/sqrt :k/open :k/close
   :k/d2 :k/d0 :k/d0 :k/eq :k/d1 :k/d5 :k/shift :k/div :k/add :k/shift :k/del])

(defn demo [m cx]
  (when (even? (quot (:now cx) 300))
    (nth script (mod (:n m) (count script)))))

(defapp rpn
  {:id :plisp/rpn :name "Calc RPN" :version 1 :demo-every 300
   :help {:lines ["3 = 4 +  READS 7" "=  ENTER  ( SWAP" ")  ROLL  ANS LAST X" "DEL BACK, SHIFT: CLR" "HOLD SHIFT  KEYS"] :theme :light}
   :keys {[:d0 :d1 :d2 :d3 :d4 :d5 :d6 :d7 :d8 :d9 :dot] "type a number" [:add :sub :mul :div] "the four operations"
          :eq "enter; SHIFT: drop" :open "swap X and Y" :close "roll; SHIFT: up" :del "back; SHIFT: clear"
          :spc "sign" :sqrt "root; SHIFT: square" :mr "recall; SHIFT: clear" :mplus "M+; SHIFT: M-"
          :ans "last X" :wheel "roll the stack" :click "enter" :shift "hold: key map"}
   :screen :stretch
   :requires #{:display/at-least-128x64} :input #{:raw}
   :store {:rpn/s 1024}}
  :init   init
  :update update-fn
  :view   draw
  :demo   demo
  :subs   subscriptions)
