(ns plisp.plot
  "Plot: draw graphs, trace them and find where they cross zero, peak or dip. Five screens, one
  press away: SHIFT 1 Fns, 2 Plot, 3 Trace, 4 Table, 5 View. The left wheel moves, the right wheel
  zooms. In Trace, SHIFT 6, 7 or 8 finds a root, a minimum or a maximum between two clicks.
  Every number is a whole count of thousandths, so 1.25 is 1250: whole numbers are exact and fast
  on the calculator."
  (:require [plisp.app :refer [defapp]]
            [plisp.view :as pv]))

;; ---- numbers: whole thousandths

(def S 1000)
(def pi-m 3142)
(def half-pi 1571)
(def two-pi 6283)

(defn- mul [a b] (quot (* a b) S))

(def U 1000000)
(def pi-u 3141593)
(def two-pi-u 6283185)

(defn- mul-u [a b] (quot (* a b) U))

(defn- round-milli
  "Millionths to the nearest thousandth."
  [v]
  (if (neg? v) (- (quot (+ (- v) 500) 1000)) (quot (+ v 500) 1000)))

(defn sin-m
  "sin of x (thousandths of a radian), in thousandths. Worked in millionths: fold into ±pi/2,
  then Taylor to x^9."
  [x]
  (let [half-u (quot pi-u 2)
        t (mod (* x 1000) two-pi-u)
        t (if (> t pi-u) (- t two-pi-u) t)
        t (cond (> t half-u) (- pi-u t) (< t (- half-u)) (- (- pi-u) t) :else t)
        t2 (mul-u t t) t3 (mul-u t2 t) t5 (mul-u t3 t2) t7 (mul-u t5 t2) t9 (mul-u t7 t2)]
    (round-milli (+ t (- (quot t3 6)) (quot t5 120) (- (quot t7 5040)) (quot t9 362880)))))

(defn cos-m [x] (sin-m (+ x half-pi)))

(defn isqrt
  "The whole square root of n >= 0."
  [n]
  (if (< n 2)
    n
    (loop [r n]
      (let [nr (quot (+ r (quot n r)) 2)]
        (if (>= nr r) r (recur nr))))))

(defn sqrt-m [x] (when (>= x 0) (isqrt (* x S))))

;; ---- functions: y = a * g(b * x), a and b in thousandths

(def kinds [:x :sq :cube :sqrt :inv :sin :cos :abs])

(def far 2000000) ;; past 2000 a curve has a break: keeps x^3 inside 64-bit whole numbers

(defn- g [kind u]
  (when (<= (abs u) far)
   (case kind
    :x u
    :sq (mul u u)
    :cube (mul (mul u u) u)
    :sqrt (sqrt-m u)
    :inv (when-not (zero? u) (quot (* S S) u))
    :sin (sin-m u)
    :cos (cos-m u)
    :abs (abs u)
    nil)))

(defn f-at
  "The value of function f at x, or nil where it has none (sqrt of a negative, 1/0)."
  [f x]
  (when f
    (let [v (g (:kind f) (mul (:b f) x))
          y (when v (mul (:a f) v))]
      (when (and y (<= (abs y) (* 1000 far))) y))))

(defn fmt
  "Thousandths as a short decimal: 1250 -> \"1.25\", -500 -> \"-0.5\", 3000 -> \"3\"."
  [v]
  (if (nil? v)
    "--"
    (let [neg (neg? v) a (abs v) w (quot a S) fr (rem a S)
          fs (loop [s (subs (str (+ S fr)) 1)]
               (if (and (pos? (count s)) (= \0 (nth s (dec (count s))))) (recur (subs s 0 (dec (count s)))) s))]
      (str (if neg "-" "") w (if (pos? (count fs)) (str "." fs) "")))))

(defn- round-to
  "v rounded to d decimals (d from 0 to 3), still in thousandths."
  [v d]
  (let [q (case d 0 1000 1 100 2 10 1)
        r (* q (quot (+ (abs v) (quot q 2)) q))]
    (if (neg? v) (- r) r)))

(defn readout
  "head X=x Y=y in at most 21 characters: fewer decimals, never cut digits."
  [head x y]
  (loop [d 3]
    (let [f (fn [v] (if (nil? v) "--" (fmt (round-to v d))))
          s (str head "X=" (f x) " Y=" (f y))]
      (if (or (<= (count s) 21) (zero? d)) s (recur (dec d))))))

(defn- body
  "g(b x) as a Clojure form."
  [kind b]
  (let [u (if (= b S) "x" (str "(* " (fmt b) " x)"))]
    (case kind
      :x u :sq (str "(* " u " " u ")") :cube (str "(* " u " " u " " u ")")
      :sqrt (str "(sqrt " u ")") :inv (str "(/ 1 " u ")") :sin (str "(sin " u ")")
      :cos (str "(cos " u ")") :abs (str "(abs " u ")") "")))

(defn label
  "The function as a short Clojure form: (* 2 (sin x))."
  [f]
  (if (nil? f)
    "="
    (let [b (body (:kind f) (:b f))]
      (if (= (:a f) S) b (str "(* " (fmt (:a f)) " " b ")")))))

;; ---- solving between two bounds

(defn root
  "A root of f in [a b] by bisection, or nil when f does not change sign there."
  [f a b]
  (let [lo (min a b) hi (max a b) flo (f-at f lo) fhi (f-at f hi)]
    (cond
      (or (nil? flo) (nil? fhi)) nil
      (zero? flo) lo
      (zero? fhi) hi
      (= (neg? flo) (neg? fhi)) nil
      :else (loop [lo lo hi hi flo flo n 0]
              (if (or (<= (- hi lo) 1) (> n 64))
                (if (< (abs flo) (abs (or (f-at f hi) 0))) lo hi)
                (let [m (quot (+ lo hi) 2) fm (f-at f m)]
                  (cond (nil? fm) nil
                        (= (neg? fm) (neg? flo)) (recur m hi fm (inc n))
                        :else (recur lo m flo (inc n)))))))))

(defn extreme
  "The x of the least (sign 1) or greatest (sign -1) value of f in [a b]: 64 samples, then a
  ternary search around the best one."
  [f a b sign]
  (let [lo (min a b) hi (max a b)
        score (fn [x] (let [y (f-at f x)] (when y (* sign y))))
        better (fn [x x2] (let [s (score x) s2 (score x2)] (cond (nil? s) false (nil? s2) true :else (< s s2))))
        step (max 1 (quot (- hi lo) 64))
        best (loop [x lo best lo] (if (> x hi) best (recur (+ x step) (if (better x best) x best))))]
    (when (score best)
      ;; Near the best sample, the turning point is where f(x+h) - f(x-h) changes sign: a far
      ;; sharper test than comparing values, which are flat there in whole thousandths.
      (let [h (max 300 (* 4 step))
            d (fn [x] (let [a (score (- x h)) b (score (+ x h))] (when (and a b) (- b a))))
            l (max lo (- best h)) r (min hi (+ best h)) dl (d l) dr (d r)]
        (if (and dl dr (neg? dl) (pos? dr))
          (loop [l l r r n 0]
            (if (or (<= (- r l) 1) (> n 64))
              l
              (let [mid (quot (+ l r) 2) dm (d mid)]
                (cond (nil? dm) best
                      (neg? dm) (recur mid r (inc n))
                      :else (recur l mid (inc n))))))
          best)))))

;; ---- the window

(def W "The screen's width when nothing says (128 x 64); a window carries its screen's :w and :h." 128)
(def H 64)
(defn- vw [v] (:w v W))
(defn- vh [v] (:h v H))
(defn- plot-h [v] (- (vh v) 8)) ;; Trace keeps the bottom 8 rows for its readout

(defn col->x [v i] (+ (:x0 v) (quot (* (- (:x1 v) (:x0 v)) i) (dec (vw v)))))
(defn x->col [v x] (quot (* (- x (:x0 v)) (dec (vw v))) (max 1 (- (:x1 v) (:x0 v)))))
(defn y->row [v y] (- (dec (vh v)) (quot (* (- y (:y0 v)) (dec (vh v))) (max 1 (- (:y1 v) (:y0 v))))))

(def min-span 20)        ;; 0.02 across: deeper zoom shows the 0.001 steps
(def max-span 2000000)   ;; 2000 across: keeps x^3 inside 64-bit whole numbers

(defn- fix-span [lo hi]
  (let [span (- hi lo) mid (quot (+ lo hi) 2)]
    (cond (< span min-span) [(- mid (quot min-span 2)) (+ mid (quot min-span 2))]
          (> span max-span) [(- mid (quot max-span 2)) (+ mid (quot max-span 2))]
          :else [lo hi])))

(def edge 1000000) ;; the window stays inside ±1000

(defn- inside [[lo hi]]
  (cond (< lo (- edge)) [(- edge) (+ (- edge) (- hi lo))]
        (> hi edge) [(- edge (- hi lo)) edge]
        :else [lo hi]))

(defn view [x0 x1 y0 y1]
  (let [[x0 x1] (inside (fix-span x0 x1)) [y0 y1] (inside (fix-span y0 y1))] {:x0 x0 :x1 x1 :y0 y0 :y1 y1}))

(defn zoom-about
  "The window scaled by num/den about the point (ax, ay): 4/5 zooms in, 5/4 out."
  [v ax ay num den]
  (let [z (fn [lo a] (+ a (quot (* (- lo a) num) den)))]
    (view (z (:x0 v) ax) (z (:x1 v) ax) (z (:y0 v) ay) (z (:y1 v) ay))))

(defn pan [v dx dy]
  (view (+ (:x0 v) dx) (+ (:x1 v) dx) (+ (:y0 v) dy) (+ (:y1 v) dy)))

;; ---- the model

(def presets ["STANDARD" "SQUARE" "TRIG" "FIT" "BACK"])

(defn- on-fns [m] (vec (filter (fn [i] (and (get (:on m) i) (get (:fns m) i))) [0 1 2 3])))

(defn samples
  "Each on function's screen row at every column, as [i rows] (nil where it has no value): one
  sample a column, worked out only when the window or a function changes."
  [m]
  (let [v (:view m)]
    (mapv (fn [i]
            (let [f (get (:fns m) i)]
              [i (loop [c 0 rows []]
                   (if (= c (vw v))
                     rows
                     (let [y (f-at f (col->x v c))]
                       (recur (inc c) (conj rows (when y (y->row v y)))))))]))
          (on-fns m))))

(defn- fresh
  "The model with its window on its screen (:scr-w x :scr-h) and the samples worked out again."
  [m]
  (let [m (update m :view assoc :w (:scr-w m W) :h (:scr-h m H))]
    (assoc m :pts (samples m))))

(defn- set-view [m v] (fresh (assoc m :view v :prev (vec (take-last 8 (conj (:prev m) (:view m)))))))

(defn fit-view [m]
  (let [v (:view m)
        [lo hi] (reduce (fn [acc i]
                          (let [f (get (:fns m) i)]
                            (loop [c 0 [lo hi] acc]
                              (if (= c (vw v))
                                [lo hi]
                                (let [y (f-at f (col->x v c))]
                                  (recur (inc c) (if y [(if lo (min lo y) y) (if hi (max hi y) y)] [lo hi])))))))
                        [nil nil] (on-fns m))]
    (if (nil? lo)
      v
      (let [pad (max 100 (quot (- hi lo) 12))]
        (view (:x0 v) (:x1 v) (- lo pad) (+ hi pad))))))

(defn apply-preset [m k]
  (let [v (:view m)]
    (case k
      0 (set-view m (view -10000 10000 -10000 10000))
      1 (let [cy (quot (+ (:y0 v) (:y1 v)) 2) h (quot (* (- (:x1 v) (:x0 v)) (dec (vh v))) (* 2 (dec (vw v))))]
          (set-view m (view (:x0 v) (:x1 v) (- cy h) (+ cy h))))
      2 (set-view m (view (- two-pi) two-pi -2000 2000))
      3 (set-view m (fit-view m))
      4 (if (empty? (:prev m)) m (fresh (assoc m :view (peek (:prev m)) :prev (pop (:prev m)))))
      m)))

(def start-fns
  [{:kind :sq :a S :b S} {:kind :sin :a S :b S} {:kind :cube :a S :b S} nil])

(defn- fit
  "The room the app draws in on `screen`: the screen less `e` dots all round, where `e` is 0 at 128 x 64 and 3
  once the screen is the 200 x 120 panel's size."
  [screen]
  (let [w (:w screen W) h (:h screen H) e (if (>= h pv/min-h) 3 0)]
    {:w (- w (* 2 e)) :h (- h (* 2 e)) :e e}))

(defn init [cx]
  [(fresh {:scr-w (:w (fit (:screen cx))) :scr-h (:h (fit (:screen cx))) :scr-e (:e (fit (:screen cx)))
           :screen :trace :fns start-fns :on #{0 1} :view (view -4000 4000 -2000 6000) :prev []
           :cx 1250 :fn 0 :row 0 :preset 1 :trow 0 :find nil :msg nil :sh nil :now (:now cx)})
   []])

;; ---- moving

(defn- col-w [m] (max 1 (quot (- (:x1 (:view m)) (:x0 (:view m))) (dec (vw (:view m))))))

(defn- first-on [m start]
  (let [ons (on-fns m)]
    (if (empty? ons) start
        (or (first (filter (fn [i] (> i start)) ons)) (first ons)))))

(defn- prev-on [m start]
  (let [ons (on-fns m)]
    (if (empty? ons) start
        (or (last (filter (fn [i] (< i start)) ons)) (last ons)))))

(defn- trace-fn [m] (if (some #{(:fn m)} (on-fns m)) (:fn m) (first-on m -1)))

(defn move
  "The left wheel, or 4 and 6: pan on Plot, the cursor on Trace (the window follows it), a row
  elsewhere."
  [m n]
  (let [m (assoc m :msg nil)]
    (case (:screen m)
      :plot (set-view m (pan (:view m) (* n 8 (col-w m)) 0))
      :trace (let [x (+ (:cx m) (* n (col-w m))) v (:view m)
                   m (assoc m :cx x)]
               (cond (< x (:x0 v)) (set-view m (pan v (- x (:x0 v) (* 8 (col-w m))) 0))
                     (> x (:x1 v)) (set-view m (pan v (+ (- x (:x1 v)) (* 8 (col-w m))) 0))
                     :else m))
      :fns (assoc m :row (mod (- (:row m) n) 4))
      :view (assoc m :preset (mod (- (:preset m) n) 5))
      :table (assoc m :trow (max -200 (min 200 (- (:trow m) n))))
      m)))

(defn zoom
  "The right wheel, or + and -: n > 0 zooms in. About the centre on Plot, about the cursor on
  Trace. Elsewhere it moves like the left wheel."
  [m n]
  (let [v (:view m) [num den] (if (pos? n) [4 5] [5 4])
        once (fn [m]
               (case (:screen m)
                 :plot (set-view m (zoom-about (:view m) (quot (+ (:x0 (:view m)) (:x1 (:view m))) 2)
                                               (quot (+ (:y0 (:view m)) (:y1 (:view m))) 2) num den))
                 :trace (let [y (or (f-at (get (:fns m) (trace-fn m)) (:cx m)) (quot (+ (:y0 v) (:y1 v)) 2))]
                          (set-view m (zoom-about (:view m) (:cx m) y num den)))
                 (move m (if (pos? n) 1 -1))))]
    (if (#{:plot :trace} (:screen m))
      (reduce (fn [m _] (once m)) (assoc m :msg nil) (range (min 4 (abs n))))
      (move m n))))

(defn- next-fn [m d] (assoc m :fn (if (pos? d) (first-on m (trace-fn m)) (prev-on m (trace-fn m))) :msg nil))

(defn- go [m screen]
  (let [m (assoc m :screen screen :find nil :msg nil)]
    (if (= screen :trace)
      (let [v (:view m)]
        (assoc m :fn (trace-fn m) :cx (if (< (:x0 v) (:cx m) (:x1 v)) (:cx m) (quot (+ (:x0 v) (:x1 v)) 2))))
      m)))

(def find-names {:root "ROOT" :min "MIN" :max "MAX"})

(defn- start-find [m kind] (assoc (go m :trace) :find {:kind kind :b []} :msg (str (find-names kind) ": LEFT, CLICK")))

(defn- finish-find [m]
  (let [{:keys [kind b]} (:find m) f (get (:fns m) (trace-fn m))
        x (case kind :root (root f (first b) (second b))
                     :min (extreme f (first b) (second b) 1)
                     :max (extreme f (first b) (second b) -1))]
    (if x
      (assoc m :find nil :cx x :msg (readout (str (find-names kind) " ") x (f-at f x)))
      (assoc m :find nil :msg (str "NO " (find-names kind) " THERE")))))

(defn click
  "The wheel's click, or =: on Fns turn a row on or off; on View use a preset; on Plot go to Trace;
  on Trace set a bound while finding, else back to Plot."
  [m]
  (case (:screen m)
    :fns (let [r (:row m)]
           (if (get (:fns m) r)
             (fresh (assoc m :on (if (get (:on m) r) (disj (:on m) r) (conj (:on m) r))))
             (fresh (assoc m :fns (assoc (:fns m) r {:kind :x :a S :b S}) :on (conj (:on m) r)))))
    :view (apply-preset m (:preset m))
    :plot (go m :trace)
    :trace (if (:find m)
             (let [m (update-in m [:find :b] conj (:cx m))]
               (if (= 2 (count (:b (:find m))))
                 (finish-find m)
                 (assoc m :msg (str (find-names (:kind (:find m))) ": RIGHT, CLICK"))))
             (go m :plot))
    m))

(defn- edit-fn
  "On Fns: 4 and 6 change the body, + and - the outer factor a, * and / the inner factor b."
  [m k]
  (let [r (:row m) f (or (get (:fns m) r) {:kind :x :a S :b S})
        ki (or (first (keep-indexed (fn [i k] (when (= k (:kind f)) i)) kinds)) 0)
        f (case k
            :k/d4 (assoc f :kind (nth kinds (mod (dec ki) (count kinds))))
            :k/d6 (assoc f :kind (nth kinds (mod (inc ki) (count kinds))))
            :k/add (assoc f :a (let [a (+ (:a f) 500)] (if (zero? a) 500 (min 20000 a))))
            :k/sub (assoc f :a (let [a (- (:a f) 500)] (if (zero? a) -500 (max -20000 a))))
            :k/mul (assoc f :b (min 16000 (* 2 (:b f))))
            :k/div (assoc f :b (max 125 (quot (:b f) 2)))
            f)]
    (fresh (assoc m :fns (assoc (:fns m) r f) :on (conj (:on m) r)))))

(defn- del-fn [m]
  (let [r (:row m)] (fresh (assoc m :fns (assoc (:fns m) r nil) :on (disj (:on m) r)))))

;; ---- SHIFT: press then a key is the shifted key; held 400 ms, it shows the key map

(def map-ms 400)

(defn showing-map? [m]
  (let [sh (:sh m)] (boolean (and sh (:down sh) (>= (- (:now m) (:at sh)) map-ms)))))

(defn- shift-up [m]
  (let [sh (:sh m)]
    (if (and sh (or (:used sh) (>= (- (:now m) (:at sh)) map-ms))) (assoc m :sh nil) (assoc m :sh (when sh (assoc sh :down false))))))

(def shifted-screens {:k/d1 :fns :k/d2 :plot :k/d3 :trace :k/d4 :table :k/d5 :view})
(def shifted-finds {:k/d6 :root :k/d7 :min :k/d8 :max})

(defn- key-action [m k]
  (let [sh (:sh m)
        m (assoc m :sh (when (and sh (:down sh)) (assoc sh :used true)))
        scr (:screen m)]
    (cond
      (and sh (shifted-screens k)) (go m (shifted-screens k))
      (and sh (shifted-finds k)) (start-find m (shifted-finds k))
      sh m
      (= k :k/eq) (click m)
      (and (= scr :fns) (#{:k/d4 :k/d6 :k/add :k/sub :k/mul :k/div} k)) (edit-fn m k)
      (and (= scr :fns) (= k :k/del)) (del-fn m)
      (and (= scr :fns) (= k :k/d8)) (move m 1)
      (and (= scr :fns) (= k :k/d2)) (move m -1)
      (= k :k/d4) (move m -1)
      (= k :k/d6) (move m 1)
      (= k :k/add) (zoom m 1)
      (= k :k/sub) (zoom m -1)
      (and (= scr :trace) (= k :k/d8)) (next-fn m 1)
      (and (= scr :trace) (= k :k/d2)) (next-fn m -1)
      (= k :k/d8) (move m 1)
      (= k :k/d2) (move m -1)
      (and (= k :k/del) (:find m)) (assoc m :find nil :msg nil)
      :else m)))

(defn step
  "One event, as the next model."
  [m ev]
  (let [[tag a b] ev]
    (cond
      (= tag :wheel/turn) (if (= b :right) (zoom m a) (move m a))
      (= tag :wheel/click) (if (and (= a :right) (#{:plot :trace} (:screen m)) (not (:find m)))
                             (apply-preset m 4)
                             (click m))
      (= tag :app/resume) (assoc m :sh nil)
      (and (= tag :key) (= a :k/shift)) (assoc m :sh {:at (:now m) :down true})
      (and (= tag :key/up) (= a :k/shift)) (shift-up m)
      (= tag :key) (key-action m a)
      :else m)))

(defn update-fn
  "One event. A screen of another size (in `(:screen cx)`) is sampled again first."
  [m ev cx]
  (let [{:keys [w h e]} (when (:screen cx) (fit (:screen cx)))
        m (if (and w h (not= [w h] [(:scr-w m) (:scr-h m)])) (fresh (assoc m :scr-w w :scr-h h :scr-e e)) m)]
    [(step (assoc m :now (:now cx)) ev) []]))

(defn subscriptions [m]
  (let [sh (:sh m)]
    (if (and sh (:down sh) (not (showing-map? m))) {:timer (+ (:at sh) map-ms)} {})))

;; ---- drawing

(def tabs [[:fns "FN"] [:plot "PLOT"] [:trace "TRACE"] [:table "TBL"] [:view "VIEW"]])

(defn- header [m]
  (loop [ts tabs x 0 out []]
    (if (empty? ts)
      out
      (let [[k t] (first ts) w (* 6 (count t))
            out (conj out [:text (+ x 1) 0 t {:font :small}])
            out (if (= k (:screen m)) (conj out [:invert x 0 w 8]) out)]
        (recur (rest ts) (+ x w 4) out)))))

(defn- axes [v bottom]
  (let [out []
        out (if (< (:y0 v) 0 (:y1 v))
              (let [r (y->row v 0)] (conj out [:line 0 r (dec (vw v)) r])) out)
        out (if (< (:x0 v) 0 (:x1 v))
              (let [c (x->col v 0)] (conj out [:line c 0 c bottom])) out)]
    out))

(defn- joins?
  "Whether column c (row r) continues the curve from the column before (row prev), on a screen h tall."
  [c r prev dash h]
  (and prev r (< (abs (- r prev)) h) (or (not dash) (even? (quot c 4)))))

(defn- off? [r h] (or (neg? r) (>= r h)))

(defn curve
  "One function's rows as line segments added to out; dashed when dash; no segment across a
  break. A straight run on the screen (the same step in rows column after column) is one segment, so a curve
  costs few draw commands and little memory. One row a column; `h` is the screen's height (64 if not given)."
  ([out rows dash] (curve out rows dash H))
  ([out rows dash h]
  (loop [c 1 out out sc nil sr nil prev (nth rows 0) d nil]
    ;; sc sr: the start of the open segment; d: its step in rows a column
    (let [flush (fn [out] (if sc (conj out [:line sc sr (dec c) prev]) out))]
      (if (= c (count rows))
        (flush out)
        (let [r (nth rows c)]
          (cond
            (not (joins? c r prev dash h)) (recur (inc c) (flush out) nil nil r nil)
            ;; a step wholly above or below the screen draws nothing; one that crosses its edge stays one
            ;; column long, because the screen clamps a line's far ends
            (or (and (neg? prev) (neg? r)) (and (>= prev h) (>= r h))) (recur (inc c) (flush out) nil nil r nil)
            (or (off? prev h) (off? r h)) (recur (inc c) (conj (flush out) [:line (dec c) prev c r]) nil nil r nil)
            (nil? sc) (recur (inc c) out (dec c) prev r (- r prev))
            (= d (- r prev)) (recur (inc c) out sc sr r d)
            :else (recur (inc c) (flush out) (dec c) prev r (- r prev)))))))))

(defn- plot-group
  "The axes, every curve and the extra commands, clipped above row bottom + 1, as one group."
  [m bottom extra]
  (let [v (:view m)
        g (into [:group {:clip [0 0 (vw v) (inc bottom)]}] (axes v bottom))
        g (reduce (fn [g [i rows]] (curve g rows (odd? i) (vh v))) g (:pts m))]
    (into g extra)))

(defn- draw-plot [m]
  (let [v (:view m)]
    (-> [[:clear]]
        (conj (plot-group m (dec (vh v)) []))
        (conj [:text 1 0 "PLOT" {:font :small}]))))

(defn- draw-trace [m]
  (let [v (:view m) plot-h (plot-h v) bottom (dec plot-h) i (trace-fn m) f (get (:fns m) i)
        y (f-at f (:cx m)) c (x->col v (:cx m)) r (when y (y->row v y))
        marks (mapv (fn [b] [:line (x->col v b) 0 (x->col v b) bottom]) (:b (:find m)))
        cursor (if (and r (< -1 r plot-h))
                 [[:rect (- c 3) (- r 3) 7 7] [:line c 0 c (- r 5)]]
                 [[:line c 0 c bottom]])
        text (or (:msg m) (readout (str "F" (inc i) " ") (:cx m) y))]
    (-> [[:clear]]
        (conj (plot-group m bottom (into marks cursor)))
        (conj [:fill 0 plot-h (vw v) (- (vh v) plot-h)])
        (conj [:text 1 (inc plot-h) (subs text 0 (min (quot (vw v) 6) (count text))) {:font :small :ink :white}]))))

(defn- draw-fns [m scr]
  (let [most (- (quot (:w scr) 6) 3)
        rows (map-indexed
              (fn [r f]
                (let [y (+ 10 (* 11 r)) on (get (:on m) r)
                      s (str "F" (inc r) " " (label f))]
                  (cond-> [[:rect 1 (+ y 1) 5 5]]
                    on (conj [:fill 1 (+ y 1) 5 5])
                    (and f (odd? r)) (into [[:line 8 (+ y 3) 9 (+ y 3)] [:line 12 (+ y 3) 13 (+ y 3)]])
                    (and f (even? r)) (conj [:line 8 (+ y 3) 13 (+ y 3)])
                    true (conj [:text 16 y (subs s 0 (min most (count s))) {:font :small}])
                    (= r (:row m)) (conj [:invert 0 (dec y) (:w scr) 9]))))
              (:fns m))]
    (-> (into [[:clear]] (header m))
        (into (apply concat rows))
        (conj [:text 1 (pv/y scr :bottom 7 1) "4 6 KIND  + - * /" {:font :small}]))))

(defn- draw-table
  "x and two functions' values: the two columns share the width right of x (42 px each on 128),
  as many rows as fit under the heading."
  [m scr]
  (let [ons (vec (take 2 (on-fns m))) step 500
        cw (quot (- (:w scr) 44) 2)
        chars (quot (- cw 2) 6)
        rows (map (fn [r] (let [x (* step (+ (:trow m) r))]
                            (into [[:text 1 (+ 17 (* 8 r)) (fmt x) {:font :small}]]
                                  (map-indexed (fn [j i] [:text (+ 44 (* cw j)) (+ 17 (* 8 r))
                                                          (let [s (fmt (f-at (get (:fns m) i) x))] (subs s 0 (min chars (count s))))
                                                          {:font :small}])
                                               ons))))
                  (range (quot (- (:h scr) 16) 8)))]
    (-> (into [[:clear]] (header m))
        (conj [:text 1 9 "X" {:font :small}])
        (into (map-indexed (fn [j i] [:text (+ 44 (* cw j)) 9 (str "F" (inc i)) {:font :small}]) ons))
        (conj [:line 0 16 (dec (:w scr)) 16] [:line 41 9 41 (dec (:h scr))] [:line (+ 41 cw) 9 (+ 41 cw) (dec (:h scr))])
        (into (apply concat rows)))))

(defn- draw-view
  "The window's edges on the left, the presets in a 58 px column at the right edge."
  [m scr]
  (let [v (:view m)
        px (pv/x scr :right 58)
        chars (- (quot (- px 2) 6) 5)
        nums [["XMIN" (:x0 v)] ["XMAX" (:x1 v)] ["YMIN" (:y0 v)] ["YMAX" (:y1 v)]]]
    (-> (into [[:clear]] (header m))
        (into (map-indexed (fn [k [n x]] [:text 1 (+ 11 (* 9 k)) (str n " " (let [s (fmt x)] (subs s 0 (min chars (count s))))) {:font :small}]) nums))
        (conj [:line (- px 2) 10 (- px 2) 50])
        (into (map-indexed (fn [k p] [:text (inc px) (+ 11 (* 9 k)) (subs p 0 (min 9 (count p))) {:font :small}]) presets))
        (conj [:invert px (+ 10 (* 9 (:preset m))) 58 9])
        (conj [:text 1 (pv/y scr :bottom 7 1) "TURN PICK, CLICK USE" {:font :small}]))))

(def key-map
  ["SHIFT 1-5  SCREENS" "L WHEEL 4 6  MOVE" "R WHEEL + -  ZOOM" "= CLICK  TRACE/SET" "8 2  NEXT FN"
   "SHIFT 6 7 8  ROOT MIN MAX"])

(defn- draw-map [scr]
  (let [most (quot (:w scr) 6)
        x0 (max 1 (pv/x scr :center (dec (* 6 (min most (apply max (map count key-map)))))))]
    (into [[:clear] [:fill 0 0 (:w scr) 9] [:text (pv/x scr :center 0) 1 "KEYS" {:align :center :ink :white :font :small}]]
          (map-indexed (fn [i s] [:text x0 (+ 11 (* 9 i)) (subs s 0 (min most (count s))) {:font :small}]) key-map))))

(defn draw
  "The screen, laid out on the size the model was sampled for (`:scr-w` x `:scr-h`, from `(:screen cx)`)."
  [m _screen]
  (let [scr {:w (:scr-w m W) :h (:scr-h m H)}
        e (:scr-e m 0)
        cmds (if (showing-map? m)
               (draw-map scr)
               (case (:screen m)
                 :fns (draw-fns m scr)
                 :plot (draw-plot m)
                 :trace (draw-trace m)
                 :table (draw-table m scr)
                 :view (draw-view m scr)
                 [[:clear]]))]
    ;; on a big screen the drawing sits `e` dots in from the edge
    (if (pos? e) [(first cmds) (into [:group {:at [e e]}] (rest cmds))] cmds)))

;; ---- the demo: trace, zoom about the cursor, find the peak of sin x, then Plot and View

(def demo-script
  "Keys the demo presses in turn, one every :demo-every; nil rests."
  [:k/d6 :k/d6 :k/d6 :k/d6 nil :k/add :k/add nil :k/sub :k/sub nil
   :k/d8 :k/d4 :k/d4 :k/d4 nil
   :k/shift :k/d8 :k/d4 :k/d4 :k/d4 :k/d4 :k/d4 :k/d4 :k/d4 :k/d4 :k/eq :k/d6 :k/d6 :k/d6 :k/d6 :k/d6 :k/d6 :k/d6 :k/d6 :k/d6 :k/d6 :k/d6 :k/d6 :k/d6 :k/d6 :k/d6 :k/eq nil nil nil
   :k/shift :k/d2 nil :k/sub :k/sub nil :k/add :k/add nil :k/d4 :k/d4 :k/d6 :k/d6 nil
   :k/shift :k/d5 nil :k/d2 nil nil :k/eq nil nil :k/shift :k/d2 nil :k/sub nil
   :k/shift :k/d5 nil :k/eq nil nil
   :k/shift :k/d3 nil nil nil])

(defn demo
  "Plays demo-script. A key is pressed when it is due and released (nil) between presses, so
  repeated keys arrive as presses."
  [m cx]
  (let [t (quot (:now cx) 300) n (count demo-script)]
    (when (even? t) (nth demo-script (mod (quot t 2) n)))))

(defapp plot
  {:id :plisp/plot :name "Plot" :version 1 :demo-every 150
   :help {:lines ["L WHEEL 4 6  MOVE" "R WHEEL + -  ZOOM" "=  TRACE, SET" "SHIFT 1-5  SCREENS" "HOLD SHIFT  KEYS"] :theme :light}
   :keys {:wheel "L move, R zoom" [:d4 :d6] "move" [:add :sub] "zoom in, out"
          [:click :eq] "trace, set bound" [:d8 :d2] "next, prev function"
          :mul "Fns: x faster" :div "Fns: x slower" :del "Fns: clear"
          [:d1 :d3 :d5 :d7] "SHIFT: screen, find" :shift "hold: key map"}
   :screen :stretch
   :requires #{:display/at-least-128x32} :input #{:raw}}
  :init   init
  :update update-fn
  :view   draw
  :demo   demo
  :subs   subscriptions)
