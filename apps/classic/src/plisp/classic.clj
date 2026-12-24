(ns plisp.classic
  "Calc Classic: a remix of the Calculator that works like a desk calculator. Type 2 + 3 = and
  read 5. Times and divide go before plus and minus, and ( ) group. Press = again to repeat the
  last step. DEL takes back a digit; SHIFT then DEL clears everything. Turn the wheel to look
  back along the tape. The numbers are exact, so 0.1 + 0.2 is 0.3. Hold SHIFT for the key map."
  (:require [plisp.app :refer [defapp]]
            [plisp.view :as v]))

(def map-ms 400)
(def most-digits 12)
(def most-toks 60)
(def tape-size 12)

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

;; ---- the operations

(def prec {"+" 1 "-" 1 "*" 2 "/" 2 "^" 3})
(def op-text {"+" "+" "-" "-" "*" "×" "/" "÷" "^" "^" "(" "(" ")" ")"})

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

(defn- apply-op [op a b]
  (tidy (case op "+" (+' a b) "-" (-' a b) "*" (*' a b) "/" (when-not (zero? b) (/ a b)) "^" (power a b))))

(defn- op? [t] (contains? prec t))

;; ---- reading the tokens, with times before plus

(defn- reduce-top [[vals ops]]
  (let [b (peek vals) a (peek (pop vals)) r (when (some? a) (apply-op (peek ops) a b))]
    (when r [(conj (pop (pop vals)) r) (pop ops)])))

(defn- push-op [st op]
  (loop [st st]
    (let [top (peek (second st))]
      (if (and (op? top) (if (= op "^") (> (prec top) (prec op)) (>= (prec top) (prec op))))
        (when-let [st (reduce-top st)] (recur st))
        [(first st) (conj (second st) op)]))))

(defn- close-paren [st]
  (loop [st st]
    (let [top (peek (second st))]
      (cond (nil? top) st
            (= top "(") [(first st) (pop (second st))]
            :else (when-let [st (reduce-top st)] (recur st))))))

(defn run-toks
  "[values operators] after reading `toks`, or nil when a step fails (a divide by 0)."
  [toks]
  (reduce (fn [st t]
            (when st
              (cond (number? t) [(conj (first st) t) (second st)]
                    (map? t) [(conj (first st) (:q t)) (second st)]
                    (= t "(") [(first st) (conj (second st) t)]
                    (= t ")") (close-paren st)
                    :else (push-op st t))))
          [[] []] toks))

(defn- finish [st]
  (loop [st st]
    (cond (nil? st) nil
          (empty? (second st)) (peek (first st))
          (= "(" (peek (second st))) (recur [(first st) (pop (second st))])
          :else (recur (reduce-top st)))))

(defn- value-of [toks] (finish (run-toks toks)))

(defn- tok-text [t] (cond (number? t) (fmt t) (map? t) (:t t) :else (op-text t)))

(defn- toks->str [toks] (apply str (map tok-text toks)))

(defn- depth [toks] (reduce (fn [n t] (cond (= t "(") (inc n) (= t ")") (dec n) :else n)) 0 toks))

(defn- last-step
  "[op operand] of the last operator outside any ( ): what = does again."
  [toks]
  (loop [i (dec (count toks)) d 0]
    (when (>= i 0)
      (let [t (nth toks i)]
        (cond (= t ")") (recur (dec i) (inc d))
              (= t "(") (recur (dec i) (dec d))
              (and (zero? d) (op? t)) (when-let [b (value-of (subvec toks (inc i)))] [t b])
              :else (recur (dec i) d))))))

;; ---- the model

(def fresh {:toks [] :entry nil :cur nil :ct nil :done nil :again nil :err false :pos nil})

(defn- operand [m] (cond (:entry m) (entry->q (:entry m)) (some? (:cur m)) (:cur m) :else nil))

(defn- running [m] (when-let [st (run-toks (:toks m))] (peek (first st))))

(defn shown-value
  "The number on the bottom line."
  [m]
  (or (operand m) (when (:done m) (:res m)) (running m) 0))

(defn- save [m]
  [:store/put :classic/s {:v 1 :mem (q->s (:mem m)) :res (q->s (or (:res m) 0))
                          :tape (mapv (fn [t] {:e (:e t) :r (:r t) :q (let [x (q->s (:q t))] (if (> (count x) 60) (q->s (round-to (:q t))) x))}) (:tape m))}])

(defn- good-save? [s] (and (map? s) (= 1 (:v s)) (string? (:mem s)) (vector? (:tape s))))

(defn init [cx]
  (let [s (get-in cx [:saved :classic/s])
        s (when (good-save? s) s)
        tape (vec (keep (fn [t] (when-let [q (and (string? (:q t)) (s->q (:q t)))] {:e (str (:e t)) :r (str (:r t)) :q q}))
                        (:tape s)))]
    [(merge fresh {:mem (or (and s (s->q (:mem s))) 0) :res (or (and s (string? (:res s)) (s->q (:res s))) 0)
                   :tape tape :sh nil :now (:now cx) :n 0})
     []]))

(defn- start-number
  "Before a new number: after = or an error start over, after ) times is meant."
  [m]
  (let [m (if (or (:done m) (:err m)) (merge m fresh) m)]
    (if (and (nil? (:entry m)) (nil? (:cur m)) (= ")" (peek (:toks m))))
      (update m :toks conj "*")
      m)))

(defn- put-value [m q]
  (let [m (start-number m)] (assoc m :entry nil :cur q :ct nil)))

(defn- type-char [m ch]
  (let [m (start-number m)
        m (if (some? (:cur m)) (assoc m :cur nil :ct nil) m)
        e (or (:entry m) "")
        neg (= \- (first e))
        body (if neg (subs e 1) e)
        digits (count (remove #(= \. %) body))]
    (cond
      (= ch \.) (if (index-of body \.) m (assoc m :entry (str e (if (= "" body) "0." "."))))
      (>= digits most-digits) m
      (= "0" body) (assoc m :entry (str (if neg "-" "") ch))
      :else (assoc m :entry (str e ch)))))

(defn- push-operand [m]
  (if-let [q (operand m)]
    (assoc m :toks (conj (:toks m) (if (and (:ct m) (nil? (:entry m))) {:q q :t (:ct m)} q)) :entry nil :cur nil :ct nil)
    m))

(defn- check [m] (if (run-toks (:toks m)) m (assoc m :err true)))

(defn- press-op [m op]
  (cond
    (:err m) m
    (>= (count (:toks m)) most-toks) m
    (:done m) (assoc (merge m fresh) :toks [(:res m) op])
    (operand m) (check (update (push-operand m) :toks conj op))
    (op? (peek (:toks m))) (assoc m :toks (conj (pop (:toks m)) op))
    (= "(" (peek (:toks m))) m
    (empty? (:toks m)) (assoc m :toks [0 op])
    :else (check (update m :toks conj op))))

(defn- open-paren [m]
  (let [m (if (or (:done m) (:err m)) (merge m fresh) m)]
    (cond (>= (count (:toks m)) most-toks) m
          (operand m) (update (push-operand m) :toks into ["*" "("])
          (= ")" (peek (:toks m))) (update m :toks into ["*" "("])
          :else (update m :toks conj "("))))

(defn- close [m]
  (cond (or (:err m) (:done m) (<= (depth (:toks m)) 0)) m
        (operand m) (check (update (push-operand m) :toks conj ")"))
        (= ")" (peek (:toks m))) (update m :toks conj ")")
        :else m))

(defn- add-tape [m e r q]
  (assoc m :tape (vec (take-last tape-size (conj (:tape m) {:e (tail e 40) :r r :q q})))))

(defn- equals [m]
  (cond
    (:err m) [m []]
    (:done m)
    (if-let [[op b] (:again m)]
      (if-let [r (apply-op op (:res m) b)]
        (let [m (add-tape (assoc m :res r :done (str (fmt (:res m)) (op-text op) (fmt b) "="))
                          (str (fmt (:res m)) (op-text op) (fmt b)) (fmt r) r)]
          [m [(save m)]])
        [(assoc m :err true :done nil) []])
      [m []])
    :else
    (let [toks (:toks m)
          toks (cond (operand m) (:toks (push-operand m))
                     (op? (peek toks)) (conj toks (or (running m) 0))
                     :else toks)
          toks (if (= "(" (peek toks)) (conj toks 0) toks)
          toks (into toks (repeat (max 0 (depth toks)) ")"))
          r (value-of toks)
          e (toks->str toks)]
      (cond
        (empty? toks) [m []]
        (nil? r) [(assoc m :err true :toks [] :entry nil :cur nil :ct nil) []]
        :else (let [m (add-tape (assoc (merge m fresh) :res r :done (str e "=") :again (last-step toks)) e (fmt r) r)]
                [m [(save m)]])))))

(defn- del [m]
  (let [e (:entry m) toks (:toks m)]
    (cond
      (or (:err m) (:done m)) (merge m fresh)
      (and e (> (count (if (= \- (first e)) (subs e 1) e)) 1) (not= e "-0")) (assoc m :entry (subs e 0 (dec (count e))))
      (and e (not= "0" e)) (assoc m :entry "0")
      (or e (some? (:cur m))) (assoc m :entry nil :cur nil :ct nil)
      (empty? toks) m
      :else (let [toks (pop toks)]
              (cond (number? (peek toks)) (assoc m :toks (pop toks) :cur (peek toks))
                    (map? (peek toks)) (assoc m :toks (pop toks) :cur (:q (peek toks)) :ct (:t (peek toks)))
                    :else (assoc m :toks toks))))))

(defn- group-start
  "Where the ( ) group that ends the tokens begins."
  [toks]
  (loop [i (dec (count toks)) d 0]
    (let [t (nth toks i) d (cond (= t ")") (inc d) (= t "(") (dec d) :else d)]
      (if (or (zero? d) (zero? i)) i (recur (dec i) d)))))

(defn- unary
  "f applied to the number on show; it becomes the number being worked on."
  [m f]
  (cond
    (:err m) m
    (and (nil? (operand m)) (= ")" (peek (:toks m))))
    (let [toks (:toks m) i (group-start toks) r (tidy (some-> (value-of (subvec toks i)) f))]
      (if r (assoc m :toks (subvec toks 0 i) :cur r :ct nil) (assoc m :err true :toks [] :entry nil :cur nil :ct nil)))
    :else (let [r (tidy (f (shown-value m)))
                m (if (:done m) (merge m fresh) m)]
            (if r (assoc m :entry nil :cur r :ct nil) (assoc m :err true :toks [] :entry nil :cur nil :ct nil)))))

(defn- sign [m]
  (let [e (:entry m)]
    (cond
      (and e (not (:done m))) (assoc m :entry (if (= \- (first e)) (subs e 1) (str "-" e)))
      ;; after an operator, the sign starts the next number: 5 - SIGN 3 is 5 - -3
      (and (nil? (:cur m)) (not (:done m)) (not (:err m)) (not= ")" (peek (:toks m))))
      (assoc m :entry "-0")
      :else (unary m -'))))

(defn- percent [m]
  (let [toks (:toks m)
        prev (peek toks)
        base (when (and (not (:done m)) (#{"+" "-"} prev)) (value-of (pop toks)))]
    (let [x (shown-value m)
          m2 (unary m (fn [x] (if base (/ (*' base x) 100) (/ x 100))))]
      (if (or (:err m2) (= m2 m)) m2 (assoc m2 :ct (str (fmt x) "%"))))))

(defn- memory [m f]
  (let [x (shown-value m)
        m (if (:entry m) (assoc m :entry nil :cur x :ct nil) m)
        m (assoc m :mem (or (tidy (f (:mem m) x)) (:mem m)))]
    [m [(save m)]]))

;; ---- the tape: turn back through earlier answers

(defn- browse [m n]
  (let [c (count (:tape m))
        p (+ (or (:pos m) (if (:done m) (dec c) c)) n)]
    (assoc m :pos (when (and (pos? c) (< p c)) (max 0 p)))))

(defn- recall [m]
  (let [t (nth (:tape m) (:pos m))] (assoc (put-value (assoc m :pos nil) (:q t)) :pos nil)))

;; ---- keys

(defn- shift-down [m now] (assoc m :sh {:at now :down true}))

(defn- shift-up [m now]
  (let [sh (:sh m)]
    (if (and sh (or (:used sh) (>= (- now (:at sh)) map-ms))) (assoc m :sh nil) (assoc m :sh (when sh {:at (:at sh) :down false})))))

(defn showing-map? [m]
  (let [sh (:sh m)] (boolean (and sh (:down sh) (>= (- (:now m) (:at sh)) map-ms)))))

(def digit-chars {:k/d0 \0 :k/d1 \1 :k/d2 \2 :k/d3 \3 :k/d4 \4 :k/d5 \5 :k/d6 \6 :k/d7 \7 :k/d8 \8 :k/d9 \9 :k/dot \.})
(def op-keys {:k/add "+" :k/sub "-" :k/mul "*" :k/div "/"})

(defn- key-action [m k shifted]
  (cond
    (and shifted (= k :k/del)) [(merge m fresh) []]
    (and shifted (= k :k/mr)) (memory m (fn [_ _] 0))
    (and shifted (= k :k/mplus)) (memory m -')
    (and shifted (= k :k/sqrt)) [(unary m #(*' % %)) []]
    (and shifted (= k :k/mul)) [(press-op m "^") []]
    (and shifted (= k :k/div)) [(percent m) []]
    (and shifted (= k :k/sub)) [(sign m) []]
    shifted [m []]
    (digit-chars k) [(type-char m (digit-chars k)) []]
    (op-keys k) [(press-op m (op-keys k)) []]
    (= k :k/eq) (equals m)
    (= k :k/open) [(open-paren m) []]
    (= k :k/close) [(close m) []]
    (= k :k/del) [(del m) []]
    (= k :k/spc) [(sign m) []]
    (= k :k/sqrt) [(unary m root) []]
    (= k :k/mr) [(put-value m (:mem m)) []]
    (= k :k/mplus) (memory m +')
    (= k :k/ans) [(put-value m (:res m)) []]
    :else [m []]))

(defn update-fn
  "Handles one event."
  [m ev cx]
  (let [now (:now cx)
        m (assoc m :now now)
        tag (first ev)
        k (second ev)]
    (cond
      (= tag :app/resume) [(assoc m :sh nil :pos nil) []]
      (and (= tag :key) (= k :k/shift)) [(shift-down (update m :n inc) now) []]
      (and (= tag :key/up) (= k :k/shift)) [(shift-up m now) []]
      (= tag :wheel/turn) [(browse m k) []]
      (= tag :wheel/click) (if (:pos m) [(recall m) []] (equals m))
      (and (= tag :key) (:pos m) (= k :k/eq)) [(recall m) []]
      (= tag :key)
      (let [shifted (:sh m)
            m (assoc m :sh (when (and shifted (:down shifted)) (assoc shifted :used true)) :pos nil :n (inc (:n m)))]
        (key-action m k (some? shifted)))
      :else [m []])))

(defn subscriptions [m]
  (let [sh (:sh m)]
    (if (and sh (:down sh) (not (showing-map? m))) {:timer (+ (:at sh) map-ms)} {})))

;; ---- drawing: the Calculator's layout, tape above, the number on the bottom right

(defn lines
  "[line 1, line 2]: the sum so far and the number on show."
  [m]
  (if-let [p (:pos m)]
    (let [t (nth (:tape m) p)] [(str (:e t) "=") (:r t)])
    [(or (:done m) (str (toks->str (:toks m)) (or (:entry m) (when (some? (:cur m)) (or (:ct m) (fmt (:cur m)))) "")))
     (cond (:err m) "Error" (:entry m) (:entry m) :else (fmt (shown-value m)))]))

(defn status
  "The status strip: open ( count, S for SHIFT, M for memory."
  [m]
  (let [d (depth (:toks m))]
    (apply str (interpose " " (remove nil? [(cond (<= d 0) nil (<= d 3) (apply str (repeat d "(")) :else (str "(" d))
                                            (when (:sh m) "S")
                                            (when-not (zero? (:mem m)) "M")])))))

(def key-map
  ["SHIFT DEL  ALL CLEAR" "DEL  BACK" "SPC  SIGN  SHIFT /  %" "ROOT  SHIFT: SQUARE" "SHIFT *  POWER"
   "MR M+  SHIFT: MC M-" "TURN  TAPE  C  MENU"])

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
    (let [w (:w scr) h (:h scr) cols (quot w 6)
          cols (min 64 cols)
          y1 (- h 21) y2 (- h 10)
          [l1 l2] (lines m)
          ;; the line on show is never also a tape row above it
          upto (or (:pos m) (if (and (:done m) (seq (:tape m))) (dec (count (:tape m))) (count (:tape m))))
          rows (min upto (max 0 (quot (- y1 10) 11)))
          above (subvec (:tape m) (- upto rows) upto)
          typing (and (nil? (:pos m)) (nil? (:done m)) (not (:err m)))
          shown (tail l1 cols)
          info (when-let [p (:pos m)] (str (inc p) "/" (count (:tape m))))]
      (-> [[:clear] [:text 0 1 (status m) {:font :small}]]
          (cond-> info (conj [:text (dec w) 1 info {:font :small :align :right}]))
          (into (mapcat
                 (fn [i t]
                   (let [y (- y1 (* 11 (- rows i)))
                         r (:r t)]
                     [[:text 0 y (tail (:e t) (max 1 (- cols (count r) 1)))]
                      [:text (dec w) y r {:align :right}]]))
                 (range) above))
          (conj [:text 0 y1 shown])
          (cond-> typing (conj [:fill (* 6 (min (dec cols) (count shown))) (+ y1 10) 5 1]))
          (conj [:text (dec w) y2 (tail l2 cols) {:align :right}])))))

;; ---- the demo: a few sums, then all clear

(def script
  [:k/d1 :k/d2 :k/add :k/d7 :k/mul :k/d3 :k/eq :k/eq
   :k/d2 :k/d0 :k/d0 :k/add :k/d1 :k/d5 :k/shift :k/div :k/eq
   :k/d2 :k/shift :k/mul :k/d1 :k/d0 :k/eq :k/sqrt :k/mplus
   :k/open :k/d1 :k/add :k/d2 :k/close :k/div :k/d4 :k/eq :k/shift :k/del])

(defn demo
  [m cx]
  (when (even? (quot (:now cx) 300))
    (nth script (mod (:n m) (count script)))))

(defapp classic
  {:id :plisp/classic :name "Calc Classic" :version 1 :demo-every 300
   :help {:lines ["2 + 3 =  LIKE A CALC" "DEL BACK, SHIFT: AC" "SPC SIGN  SHIFT / %" "TURN  THE TAPE" "HOLD SHIFT  KEYS"] :theme :light}
   :keys {[:d0 :d1 :d2 :d3 :d4 :d5 :d6 :d7 :d8 :d9 :dot] "type a number" [:add :sub :mul :div] "the four operations"
          [:open :close] "group" :eq "equals; repeats" :del "back; SHIFT: clear" :spc "sign"
          :sqrt "root; SHIFT: square" :mr "recall; SHIFT: clear" :mplus "M+; SHIFT: M-"
          :ans "last answer" :wheel "the tape" :click "=, or a tape answer" :shift "hold: key map"}
   :screen :stretch
   :requires #{:display/at-least-128x64} :input #{:raw}
   :store {:classic/s 4096}}
  :init   init
  :update update-fn
  :view   draw
  :demo   demo
  :subs   subscriptions)
