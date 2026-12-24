(ns plisp.beam
  "Beam: shear, moment and deflection, US or SI. Simpson's rule between stations is exact."
  (:require [plisp.app :refer [defapp]]))

(defn- div-round [a b]
  (if (neg? a) (- (quot (+' (*' 2 (- a)) b) (*' 2 b))) (quot (+' (*' 2 a) b) (*' 2 b))))

(defn fmt [q]
  (let [neg (neg? q) a (abs q) w (quot a 1000) fr (rem a 1000)
        fs (loop [s (subs (str (+ 1000 fr)) 1)]
             (if (and (pos? (count s)) (= \0 (nth s (dec (count s))))) (recur (subs s 0 (dec (count s)))) s))]
    (str (if (and neg (pos? a)) "-" "") w (if (pos? (count fs)) (str "." fs) ""))))

(defn fmt-n [q n]
  (loop [u 1]
    (let [s (fmt (* u (div-round q u)))]
      (if (or (<= (count s) n) (= u 1000)) s (recur (* u 10))))))

(defn fmt-sig [q]
  (let [w (count (str (quot (abs q) 1000))) sign (if (neg? q) 1 0)]
    (fmt-n q (+ sign (if (>= w 4) w 5)))))

;; ---- units: the model keeps thousandths of the unit it shows

(def units
  {:us {:len "ft" :force "kip" :dist "k/ft" :mom "k-ft" :e "ksi" :i "in4" :defl "in" :name "US"}
   :si {:len "m" :force "kN" :dist "kN/m" :mom "kN-m" :e "GPa" :i "cm4" :defl "mm" :name "SI"}})

;; thousandths of a unit -> solver unit (mm N N/m Nmm MPa mm4, um), as num / den
(def conv
  {:us {:len [3048 10000] :force [44482216 10000000] :dist [14593903 1000000]
        :mom [1355817948 1000000] :e [6894757 1000000000] :i [4162314256 10000000] :defl [254 10]}
   :si {:len [1 1] :force [1 1] :dist [1 1] :mom [1000 1] :e [1 1] :i [10 1] :defl [1 1]}})

(defn to-base [sys kind q] (let [[n d] (get-in conv [sys kind])] (div-round (*' q n) d)))
(defn from-base [sys kind b] (let [[n d] (get-in conv [sys kind])] (div-round (*' b d) n)))

(defn- even [mm] (* 2 (div-round mm 2)))

;; ---- sections: E in MPa, I in mm4

(def sections
  (mapv (fn [[n e i]] {:name n :e e :i i})
        [["CUSTOM"] ["W8X31" 199948 45785457] ["W10X33" 199948 71175573] ["W12X26" 199948 84911211]
         ["W14X30" 199948 121123345] ["W16X26" 199948 125285659] ["W18X35" 199948 212278017]
         ["W21X44" 199948 350883092] ["W24X55" 199948 561912425] ["IPE200" 210000 19430000]
         ["IPE300" 210000 83560000] ["IPE400" 210000 231300000] ["HEB200" 210000 56960000]
         ["2X10 DF" 11032 41177773] ["2X12 DF" 11032 74080869]]))

;; ---- the solver. Loads: {:k :p|:w|:m :v :a (:b)}, down and clockwise +; sagging M +, up D +

(defn- udl-len [l x] (- (min x (:b l)) (:a l)))

(defn total-load [loads]
  (reduce (fn [t l] (case (:k l)
                      :p (+' t (*' 1000 (:v l)))
                      :w (+' t (*' (:v l) (- (:b l) (:a l)))) t)) 0 loads))

(defn- load-moment [loads]
  (reduce (fn [t l] (case (:k l)
                      :p (+' t (*' 1000 (*' (:v l) (:a l))))
                      :w (+' t (quot (*' (:v l) (*' (- (:b l) (:a l)) (+ (:a l) (:b l)))) 2))
                      :m (+' t (*' 1000 (:v l))) t)) 0 loads))

(defn m-at [b x right?]
  (let [in? (fn [p] (or (< p x) (and right? (= p x))))
        m (+' (if (or (pos? x) right?) (:m0 b) 0)
              (div-round (reduce (fn [m [p r]] (if (in? p) (+' m (*' r (- x p))) m)) 0 (:R b)) 1000))]
    (reduce (fn [m l]
              (case (:k l)
                :p (if (in? (:a l)) (-' m (*' (:v l) (- x (:a l)))) m)
                :m (if (in? (:a l)) (+' m (:v l)) m)
                :w (if (> x (:a l))
                     (let [e (min x (:b l))]
                       (-' m (div-round (*' (:v l) (*' (- e (:a l)) (- (* 2 x) (:a l) e))) 2000)))
                     m) m))
            m (:loads b))))

(defn v-at [b x right?]
  (let [in? (fn [p] (or (< p x) (and right? (= p x))))
        v (div-round (reduce (fn [v [p r]] (if (in? p) (+' v r) v)) 0 (:R b)) 1000)]
    (reduce (fn [v l]
              (case (:k l)
                :p (if (in? (:a l)) (-' v (:v l)) v)
                :w (if (> x (:a l)) (-' v (div-round (*' (:v l) (udl-len l x)) 1000)) v) v))
            v (:loads b))))

(def grid 16)

(defn stations [b]
  (let [L (:L b)
        pts (concat [0 L (:s b)]
                    (map (fn [i] (even (quot (* L i) grid))) (range 1 grid))
                    (mapcat (fn [l] (if (= :w (:k l)) [(:a l) (:b l)] [(:a l)])) (:loads b)))]
    (vec (dedupe (sort (filter (fn [p] (<= 0 p L)) pts))))))

(defn integrate [b xs]
  (loop [i 0 th 0 ev 0 ths [0] evs [0] ms [] mms [] mes []]
    (if (>= (inc i) (count xs))
      {:th ths :ev evs :ms ms :mm mms :me mes}
      (let [x0 (nth xs i) x1 (nth xs (inc i)) h (- x1 x0) xm (quot (+ x0 x1) 2)
            ml (m-at b x0 true) mm (m-at b xm true) mr (m-at b x1 false)
            th1 (+' th (quot (*' h (+' ml (*' 4 mm) mr)) 6))
            ev1 (+' ev (*' h th) (quot (*' (*' h h) (+' ml (*' 2 mm))) 6))]
        (recur (inc i) th1 ev1 (conj ths th1) (conj evs ev1) (conj ms ml) (conj mms mm) (conj mes mr))))))

(defn- pos-of [xs x] (or (first (keep-indexed (fn [i p] (when (= p x) i)) xs)) 0))

(defn solve [beam]
  (let [{:keys [type L loads]} beam
        s (if (= type :over) (:s beam) L)
        tot (total-load loads) mom (load-moment loads) b (case type
            :cant (assoc beam :s L :R [[0 tot]] :m0 (- (div-round mom 1000)))
            (let [r2 (div-round mom s)] (assoc beam :s s :R [[0 (-' tot r2)] [s r2]] :m0 0)))
        xs (stations b)
        b (if (= type :fixed)
            (let [{:keys [th ev]} (integrate b xs)
                  a0 (peek th) c0 (peek ev)
                  ma (-' (div-round (*' 2 a0) L) (div-round (*' 6 c0) (*' L L)))
                  mb (-' (div-round (*' 6 c0) (*' L L)) (div-round (*' 4 a0) L))
                  dr (div-round (*' 1000 (-' mb ma)) L)
                  [[_ r1] [_ r2]] (:R b)]
              (assoc b :m0 ma :R [[0 (+' r1 dr)] [L (-' r2 dr)]])) b)
        it (integrate b xs)
        {:keys [th ev]} it
        [th ev] (if (#{:ss :over} type)
                  (let [k (pos-of xs s) es (nth ev k)]
                    [(mapv (fn [t] (-' t (quot es s))) th)
                     (mapv (fn [e x] (-' e (+' (*' (quot es s) x) (div-round (*' (rem es s) x) s)))) ev xs)])
                  [th ev])]
    (assoc b :xs xs :th th :ev ev :ms (:ms it) :mm (:mm it) :me (:me it)
           :vl (mapv (fn [x] (if (pos? x) (v-at b x false) 0)) xs)
           :vr (mapv (fn [x] (if (< x L) (v-at b x true) 0)) xs)
           :EI (*' (:E beam) (:I beam))
           :m1 (if (= type :fixed) (peek (:me it)) 0))))

(defn- seg-of [xs x]
  (loop [i 0] (if (and (< (inc i) (dec (count xs))) (>= x (nth xs (inc i)))) (recur (inc i)) i)))

(defn- ev-in [sol i x]
  (let [x0 (nth (:xs sol) i) h (- x x0)]
    (if (zero? h)
      (nth (:ev sol) i)
      (let [ml (nth (:ms sol) i) mm (m-at sol (quot (+ x0 x) 2) true)]
        (+' (nth (:ev sol) i) (*' h (nth (:th sol) i)) (quot (*' (*' h h) (+' ml (*' 2 mm))) 6))))))

(defn- um-of [sol ev]
  (long (max -999999999999999 (min 999999999999999 (div-round ev (max 1 (quot (:EI sol) 1000)))))))

(defn defl-um [sol x] (um-of sol (ev-in sol (seg-of (:xs sol) x) x)))

(defn- diagram-points [sol k]
  (let [xs (:xs sol) L (:L sol)]
    (case k
      0 (concat [[0 0]] (mapcat (fn [x l r] [[x l] [x r]]) xs (:vl sol) (:vr sol)) [[L 0]])
      1 (concat [[0 0]]
                (mapcat (fn [x0 x1 a b c] [[x0 a] [(quot (+ x0 x1) 2) b] [x1 c]])
                        xs (rest xs) (:ms sol) (:mm sol) (:me sol)) [[L 0]])
      (map (fn [x e] [x (um-of sol e)]) xs (:ev sol)))))

(defn- best-by [f xs] (reduce (fn [b x] (if (or (nil? b) (> (f x) (f b))) x b)) nil xs))

(defn extremes [sol]
  (let [xs (:xs sol) n (count xs)
        turns (keep (fn [i]
                      (let [x0 (nth xs i) x1 (nth xs (inc i)) vl (nth (:vr sol) i) vr (nth (:vl sol) (inc i))]
                        (when (or (and (pos? vl) (neg? vr)) (and (neg? vl) (pos? vr)))
                          (+ x0 (div-round (*' (- x1 x0) vl) (-' vl vr))))))
                    (range (dec n)))
        ms (concat (diagram-points sol 1) (map (fn [x] [x (m-at sol x true)]) turns))
        vmax (best-by (fn [[_ v]] (abs v)) (diagram-points sol 0))
        mpos (best-by (fn [[_ m]] m) ms)
        mneg (best-by (fn [[_ m]] (- m)) ms)
        k (best-by (fn [i] (abs (nth (:ev sol) i))) (range n))
        f (fn [x] (abs (ev-in sol (if (< x (nth xs k)) (max 0 (dec k)) (min k (- n 2))) x)))
        dx (loop [lo (nth xs (max 0 (dec k))) hi (nth xs (min (dec n) (inc k))) j 0]
             (if (or (<= (- hi lo) 2) (> j 24))
               (best-by f [lo hi (nth xs k)])
               (let [a (+ lo (quot (- hi lo) 3)) b (- hi (quot (- hi lo) 3))]
                 (if (< (f a) (f b)) (recur a hi (inc j)) (recur lo b (inc j))))))]
    {:v vmax
     :mpos (when (> (second mpos) (max 100 (quot (abs (second mneg)) 100000))) mpos)
     :mneg (when (< (second mneg) (- (max 100 (quot (second mpos) 100000)))) mneg)
     :d [dx (defl-um sol dx)]}))

;; ---- the model -> the beam in solver units

(def types [:ss :cant :fixed :over])
(def type-names {:ss "SIMPLE" :cant "CANTILEVER" :fixed "FIXED-FIXED" :over "OVERHANG"})
(def kinds [:p :w :m])

(defn beam-of [m]
  (let [u (:units m)
        L (even (to-base u :len (:span m)))
        sec (get sections (:sec m))
        E (if (:e sec) (:e sec) (to-base u :e (:e m)))
        I (if (:i sec) (:i sec) (to-base u :i (:i m)))
        pos (fn [q] (max 0 (min L (even (to-base u :len q)))))
        s (pos (:sup m))
        loads (vec (keep (fn [l]
                           (case (:k l)
                             :p {:k :p :v (to-base u :force (:v l)) :a (pos (:a l))}
                             :m {:k :m :v (to-base u :mom (:v l)) :a (pos (:a l))}
                             :w (let [a (pos (min (:a l) (:b l))) b (pos (max (:a l) (:b l)))]
                                  (when (< a b) {:k :w :v (to-base u :dist (:v l)) :a a :b b}))))
                         (:loads m)))]
    (cond (< L 20) "SPAN TOO SHORT"
          (not (and (pos? E) (pos? I))) "E, I MUST BE ABOVE 0"
          (and (= :over (:type m)) (< s 20)) "SUPPORT B TOO CLOSE"
          :else {:type (:type m) :L L :s (if (= :over (:type m)) s L) :E E :I I :loads loads})))

;; ---- the layout

(defn layout [scr]
  (let [w (:w scr) h (:h scr) big (>= h 100) sk (if big 24 16) foot (if big 16 8)]
    {:w w :h h :big big :gx 8 :gw (- w 12) :by (- sk 8) :foot foot :d0 sk :fy (- h foot)
     :dh (quot (- h sk foot) (if big 3 1)) :cols (quot w 6)}))

(defn col->x [lay L c] (quot (* L c) (dec (:gw lay))))
(defn x->col [lay L x] (div-round (* x (dec (:gw lay))) (max 1 L)))

(defn key-points [sol ex]
  (let [pts (concat [0 (:L sol)] (map first (:R sol)) (map :a (:loads sol))
                    (keep (fn [l] (:b l)) (:loads sol))
                    (keep (fn [k] (first (get ex k))) [:v :mpos :mneg :d]))]
    (vec (dedupe (sort pts)))))

(defn- fresh [m]
  (let [b (beam-of m)]
    (if (string? b)
      (assoc m :sol nil :err b :ex nil)
      (let [sol (solve b) ex (extremes sol)]
        (assoc m :sol sol :err nil :ex ex
               :cur (min (:L sol) (max 0 (:cur m))))))))

;; ---- start

(def start-us
  {:units :us :type :ss :span 20000 :sup 15000 :sec 6 :e 29000000 :i 510000
   :loads [{:k :p :v 10000 :a 12000} {:k :w :v 1000 :a 0 :b 20000}]})

(defn- good-saved? [s]
  (and (map? s) (= 1 (:v s)) (#{:us :si} (:units s)) (some #{(:type s)} types)
       (every? integer? (map s [:span :sup :e :i :sec])) (< -1 (:sec s) (count sections))
       (vector? (:loads s)) (<= (count (:loads s)) 6)
       (every? (fn [l] (and (some #{(:k l)} kinds) (every? integer? (map l (if (= :w (:k l)) [:v :a :b] [:v :a]))))) (:loads s))))

(defn init [cx]
  (let [saved (get-in cx [:saved :beam/beam])
        base (if (good-saved? saved) (dissoc saved :v) start-us)
        scr (or (:screen cx) {:w 128 :h 64})]
    [(fresh (merge base {:screen :plot :scr scr :brow 0 :lrow 0 :lf 1 :rrow 0 :diag 1
                         :cur 0 :entry nil :msg nil :sh nil :now (:now cx)})) []]))

(def model-keys [:units :type :span :sup :sec :e :i :loads])

(defn- save [m] [:store/put :beam/beam (assoc (select-keys m model-keys) :v 1)])

;; ---- the Beam screen's rows

(defn beam-rows [m]
  (vec (concat [:type :span] (when (= :over (:type m)) [:sup]) [:sec :e :i :units])))

(def row-names {:type "SUPPORT" :span "SPAN" :sup "B AT" :sec "SECTION" :e "E" :i "I" :units "UNITS"})
(def row-kind {:span :len :sup :len :e :e :i :i})

(defn- nice-step [q]
  (let [t (max 1 (quot (abs q) 10))]
    (loop [s 1]
      (cond (>= s t) s
            (>= (* s 2) t) (* s 2)
            (>= (* s 5) t) (* s 5)
            :else (recur (* s 10))))))

(defn- len-step [m] (max 1 (nice-step (quot (:span m) 2))))

(defn- step-num [q n step lo] (max lo (* step (+ (div-round q step) n))))

(defn- convert-model [m to]
  (let [from (:units m)
        c (fn [kind q] (from-base to kind (to-base from kind q)))
        cl (fn [l] (cond-> (assoc l :v (c (case (:k l) :p :force :w :dist :m :mom) (:v l)) :a (c :len (:a l)))
                     (= :w (:k l)) (assoc :b (c :len (:b l)))))]
    (assoc m :units to :span (c :len (:span m)) :sup (c :len (:sup m)) :e (c :e (:e m)) :i (c :i (:i m))
           :loads (mapv cl (:loads m)))))

(defn- pick-section [m n]
  (let [k (mod (+ (:sec m) n) (count sections)) sec (get sections k)]
    (if (:e sec)
      (assoc m :sec k :e (from-base (:units m) :e (:e sec)) :i (from-base (:units m) :i (:i sec)))
      (assoc m :sec k))))

(defn- set-beam [m q]
  (let [row (get (beam-rows m) (:brow m))]
    (cond (not (row-kind row)) m
          (not (pos? q)) (assoc m :msg (str (row-names row) " MUST BE ABOVE 0"))
          (= :span row) (assoc m :span q :sup (min q (:sup m)))
          (= :sup row) (assoc m :sup (min q (:span m)))
          :else (assoc m :sec 0 row q))))

(defn- change-beam [m n]
  (let [row (get (beam-rows m) (:brow m)) q (get m row)]
    (case row
      :type (let [t (nth types (mod (+ (pos-of types (:type m)) n) 4))]
              (cond-> (assoc m :type t)
                (and (= t :over) (>= (:sup m) (:span m))) (assoc :sup (* 3 (quot (:span m) 4)))))
      :sec (pick-section m n)
      :units (convert-model m (if (= :us (:units m)) :si :us))
      (set-beam m (step-num q n (if (= :len (row-kind row)) (len-step m) (nice-step q)) 1)))))

;; ---- the Loads screen

(def max-loads 6)

(defn- fields [l] (if (= :w (:k l)) 4 3))

(defn- new-load [m] {:k :p :v (if (= :us (:units m)) 5000 20000) :a (quot (:span m) 2)})

(defn- retype [m l k]
  (let [u (:units m) sz (if (= :us u) {:p 5000 :w 1000 :m 10000} {:p 20000 :w 10000 :m 20000})]
    (case k
      :w {:k :w :v (:w sz) :a (:a l) :b (min (:span m) (+ (:a l) (quot (:span m) 4)))}
      {:k k :v (get sz k) :a (:a l)})))

(def load-keys [:k :v :a :b])

(defn- set-load [m q]
  (let [r (:lrow m) l (get (:loads m) r) f (:lf m)]
    (cond (nil? l) m
          (= f 0) (assoc-in m [:loads r] (retype m l q))
          :else (assoc-in m [:loads r (load-keys f)] (if (= f 1) q (max 0 (min (:span m) q)))))))

(defn- change-load [m n]
  (let [l (get (:loads m) (:lrow m))]
    (if (nil? l) m
      (let [f (min (:lf m) (dec (fields l))) q (get l (load-keys f)) m (assoc m :lf f)]
        (set-load m (case f
                      0 (nth kinds (mod (+ (pos-of kinds (:k l)) n) 3))
                      1 (let [s (nice-step q)] (* s (+ (div-round q s) n)))
                      (step-num q n (len-step m) 0)))))))

(defn- add-load [m]
  (if (>= (count (:loads m)) max-loads)
    (assoc m :msg "SIX LOADS AT MOST")
    (assoc m :loads (conj (:loads m) (new-load m)) :lrow (count (:loads m)) :lf 1)))

(defn- drop-load [m]
  (let [r (:lrow m) ls (:loads m)]
    (if (< r (count ls))
      (assoc m :loads (into (subvec ls 0 r) (subvec ls (inc r))) :lf 1) m)))

;; ---- typing a number

(defn parse [s]
  (let [neg (= \- (first s))
        [q places] (reduce (fn [[q p] c]
                             (cond (= c \-) [q p] (= c \.) [q (or p 0)] (and p (>= p 3)) [q p]
                                   :else [(+ (* q 10) (- (int c) 48)) (when p (inc p))])) [0 nil] s)
        q (* q (case places 1 100 2 10 3 1 1000))]
    (when (some (fn [c] (<= 48 (int c) 57)) s) (if neg (- q) q))))

(def digit-chars (zipmap [:k/d0 :k/d1 :k/d2 :k/d3 :k/d4 :k/d5 :k/d6 :k/d7 :k/d8 :k/d9 :k/dot] "0123456789."))

(defn- typing? [m] (some? (:entry m)))

(defn- numeric-field? [m]
  (case (:screen m)
    :beam (contains? row-kind (get (beam-rows m) (:brow m)))
    :loads (and (< (:lrow m) (count (:loads m))) (pos? (:lf m))) false))

(defn- type-char [m c]
  (let [e (or (:entry m) "")]
    (cond (and (= c \.) (some (fn [x] (= x \.)) e)) m
          (>= (count e) 9) m
          :else (assoc m :entry (str e c) :msg nil))))

(defn- commit [m]
  (let [q (parse (:entry m)) m (assoc m :entry nil)]
    (if (nil? q) m
      (fresh (case (:screen m) :beam (set-beam m q) :loads (set-load m q) m)))))

;; ---- moving

(defn- clamp-row [n k] (max 0 (min (dec n) k)))

(defn- jump [m n]
  (let [ks (if (:sol m) (key-points (:sol m) (:ex m)) []) x (:cur m)
        nx (if (pos? n)
             (or (first (filter (fn [k] (> k x)) ks)) (first ks))
             (or (last (filter (fn [k] (< k x)) ks)) (last ks)))]
    (if nx (assoc m :cur nx) m)))

(declare result-rows)

(defn move [m n]
  (let [m (assoc m :msg nil :entry nil)]
    (case (:screen m)
      :beam (assoc m :brow (clamp-row (count (beam-rows m)) (- (:brow m) n)))
      :loads (assoc m :lf 1 :lrow (clamp-row (inc (count (:loads m))) (- (:lrow m) n)))
      :plot (if (:sol m)
              (let [L (:L (:sol m)) lay (layout (:scr m)) c (+ (x->col lay L (:cur m)) n)]
                (assoc m :cur (col->x lay L (max 0 (min (dec (:gw lay)) c))))) m)
      :results (assoc m :rrow (clamp-row (count (result-rows m)) (- (:rrow m) n))) m)))

(defn change [m n]
  (let [m (assoc m :msg nil :entry nil)]
    (case (:screen m)
      :beam (fresh (change-beam m n))
      :loads (fresh (change-load m n))
      :plot (reduce (fn [m _] (jump m n)) m (range (min 4 (abs n))))
      (move m n))))

(defn click [m]
  (cond
    (typing? m) (commit m)
    (and (= :loads (:screen m)) (= (:lrow m) (count (:loads m)))) (fresh (add-load m))
    (= :loads (:screen m)) (assoc m :lf (mod (inc (:lf m)) (fields (get (:loads m) (:lrow m)))))
    (and (= :beam (:screen m)) (#{:type :sec :units} (get (beam-rows m) (:brow m)))) (change m 1)
    (= :plot (:screen m)) (assoc m :diag (mod (inc (:diag m)) 3)) :else m))

(defn- go [m screen] (assoc m :screen screen :entry nil :msg nil))

;; ---- SHIFT: then a key, or held for the key map

(def map-ms 400)

(defn showing-map? [m]
  (let [sh (:sh m)] (boolean (and sh (:down sh) (>= (- (:now m) (:at sh)) map-ms)))))

(defn- shift-up [m]
  (let [sh (:sh m)]
    (if (and sh (or (:used sh) (>= (- (:now m) (:at sh)) map-ms))) (assoc m :sh nil) (assoc m :sh (when sh (assoc sh :down false))))))

(def shifted-screens {:k/d1 :beam :k/d2 :loads :k/d3 :plot :k/d4 :results})

(def plot-keys {:k/d4 [:move -1] :k/d6 [:move 1] :k/d8 [:diag 2] :k/d2 [:diag 1]})

(defn- key-action [m k]
  (let [sh (:sh m)
        m (assoc m :sh (when (and sh (:down sh)) (assoc sh :used true)))
        scr (:screen m) edit (#{:beam :loads} scr) e (:entry m)]
    (cond
      (and sh (shifted-screens k)) (go m (shifted-screens k))
      (and sh (= k :k/d5)) (fresh (convert-model (assoc m :entry nil) (if (= :us (:units m)) :si :us)))
      sh m
      (= k :k/eq) (click m)
      (and edit (digit-chars k)) (if (numeric-field? m) (type-char m (digit-chars k)) m)
      (and e (= k :k/sub)) (assoc m :entry (if (= \- (first e)) (subs e 1) (str "-" e)))
      (and e (= k :k/del)) (assoc m :entry (when (> (count e) 1) (subs e 0 (dec (count e)))))
      (and (= scr :loads) (= k :k/del)) (fresh (drop-load m))
      (and (= scr :loads) (#{:k/open :k/close} k))
      (assoc m :entry nil :lf (clamp-row (fields (get (:loads m) (:lrow m) {:k :p})) (+ (:lf m) (if (= k :k/open) -1 1))))
      (and (= scr :plot) (plot-keys k)) (let [[a n] (plot-keys k)] (if (= a :move) (move m n) (assoc m :diag (mod (+ (:diag m) n) 3))))
      (and (not edit) (#{:k/d8 :k/d2} k)) (move m (if (= k :k/d8) 1 -1))
      (= k :k/add) (change m 1)
      (= k :k/sub) (change m -1) :else m)))

(defn step [m ev]
  (let [[tag a b] ev]
    (cond
      (= tag :wheel/turn) (if (= b :right) (change m a) (move m a))
      (= tag :wheel/click) (click m)
      (= tag :app/resume) (assoc m :sh nil)
      (and (= tag :key) (= a :k/shift)) (assoc m :sh {:at (:now m) :down true})
      (and (= tag :key/up) (= a :k/shift)) (shift-up m)
      (= tag :key) (key-action m a) :else m)))

(defn update-fn [m ev cx]
  (let [m (assoc m :now (:now cx))
        m (if (and (:screen cx) (not= (:screen cx) (:scr m))) (fresh (assoc m :scr (:screen cx))) m)
        m2 (step m ev)]
    (if (or (= (first ev) :app/suspend) (not= (select-keys m model-keys) (select-keys m2 model-keys)))
      [m2 [(save m2)]]
      [m2 []])))

(defn subscriptions [m]
  (let [sh (:sh m)]
    (if (and sh (:down sh) (not (showing-map? m))) {:timer (+ (:at sh) map-ms)} {})))

;; ---- drawing: text

(defn- u [m k] (get-in units [(:units m) k]))

(defn- show [m kind base] (from-base (:units m) kind base))

(defn- qty [m kind base] (str (fmt-sig (show m kind base)) " " (u m kind)))

(defn- clip [s n] (if (> (count s) n) (subs s 0 n) s))

(def tabs [[:beam "BEAM" 0] [:loads "LOADS" 28] [:plot "PLOT" 62] [:results "RESULT" 90]])

(defn- header [m lay]
  (conj (vec (mapcat (fn [[k t x]] (cond-> [[:text (inc x) 0 t {:font :small}]]
                                     (= k (:screen m)) (conj [:invert x 0 (inc (* 6 (count t))) 8])))
                     tabs))
        [:line 0 8 (dec (:w lay)) 8]))

(defn- footer [lay text]
  (let [y (- (:h lay) 8)]
    [[:fill 0 y (:w lay) 8]
     [:text 1 (inc y) (clip text (:cols lay)) {:font :small :ink :white}]]))

(defn- foot-text [m hint]
  (cond (:msg m) (:msg m)
        (typing? m) (str "= SET " (:entry m) "_")
        (:err m) (:err m) :else hint))

(defn- fit [lay] (max 1 (quot (- (:h lay) 18) 9)))

(defn- list-rows [lay rows sel]
  (let [fit (fit lay)
        top (max 0 (min (- sel (dec fit)) (- (count rows) fit)))
        top (max 0 (if (< sel top) sel top))]
    (apply concat (map-indexed
            (fn [i [label value]]
              (let [r (+ top i) y (+ 10 (* 9 i)) room (- (:cols lay) (count label) 1)
                    vs (if (string? value) [value] value)
                    v (or (first (filter (fn [t] (<= (count t) room)) vs)) (clip (peek vs) room))]
                (cond-> [[:text 1 y label {:font :small}] [:text (- (:w lay) 2) y v {:font :small :align :right}]]
                  (= r sel) (conj [:invert 0 (dec y) (:w lay) 9]))))
            (take fit (drop top rows))))))

(defn beam-value [m row]
  (case row
    :type (get type-names (:type m))
    (:span :sup) (str (fmt-n (get m row) 8) " " (u m :len))
    :sec (:name (get sections (:sec m)))
    (:e :i) (str (fmt-sig (get m row)) " " (u m row))
    :units (if (= :us (:units m)) "US kip ft in" "SI kN m mm") ""))

(defn- draw-beam [m lay]
  (let [rows (beam-rows m)
        shown (map-indexed (fn [i r] [(get row-names r)
                                      (if (and (= i (:brow m)) (typing? m)) (str (:entry m) "_") (beam-value m r))])
                           rows)]
    (-> (into [[:clear]] (header m lay))
        (into (list-rows lay (vec shown) (:brow m)))
        (into (footer lay (foot-text m (if (#{:type :sec :units} (get rows (:brow m))) "R TURN, CLICK: CHANGE" "TURN R, OR TYPE AND =")))))))

(defn load-parts [m l]
  (let [len (fn [q] (fmt-n q 6))]
    (case (:k l)
      :p ["P" (str (fmt-n (:v l) 7) " " (u m :force)) (str "@" (len (:a l)) " " (u m :len))]
      :w ["W" (str (fmt-n (:v l) 7) " " (u m :dist)) (str "@" (len (:a l))) (str "TO " (len (:b l)) " " (u m :len))]
      :m ["M" (str (fmt-n (:v l) 7) " " (u m :mom)) (str "@" (len (:a l)) " " (u m :len))])))

(defn- draw-loads [m lay]
  (let [ls (:loads m) n (inc (count ls)) sel (:lrow m)
        fit (fit lay)
        top (max 0 (min (- sel (dec fit)) (- n fit)))
        row (fn [out r]
              (let [y (+ 10 (* 9 (- r top))) on (= r sel)
                    parts (if (= r (count ls))
                            [(if (< r max-loads) "+ ADD A LOAD" "SIX LOADS AT MOST")]
                            (let [p (load-parts m (get ls r))] (if (and on (typing? m)) (assoc p (:lf m) (str (:entry m) "_")) p)))]
                (loop [i 0 x 1 out out]
                  (if (= i (count parts))
                    (if (and on (= r (count ls))) (conj out [:invert 0 (dec y) (:w lay) 9]) out)
                    (let [t (nth parts i) wd (* 6 (count t)) out (conj out [:text x y t {:font :small}])]
                      (recur (inc i) (+ x wd 6)
                             (if (and on (< r (count ls)) (= i (:lf m))) (conj out [:invert (dec x) (dec y) (+ wd 1) 9]) out)))))))]
    (-> (reduce row (into [[:clear]] (header m lay)) (range top (min n (+ top fit))))
        (into (footer lay (foot-text m (if (= sel (count ls)) "CLICK: ADD" "( ) FIELD R TURN DEL")))))))

;; ---- drawing: the beam

(defn- lines [x y dx flat]
  (loop [f flat out []]
    (if (empty? f) out
      (let [[a b c d] f]
        (recur (drop 4 f) (conj out [:line (+ x (* dx a)) (+ y b) (+ x (* dx c)) (+ y d)]))))))

(def pin [0 2 -3 6 0 2 3 6 -4 6 4 6])
(def roller [0 2 -3 5 0 2 3 5 -3 5 3 5 -4 7 4 7])
(def wall [0 -5 0 6 -3 -2 0 -5 -3 2 0 -1 -3 6 0 3])
(def arrow [0 0 0 -99 -2 -2 0 0 2 -2 0 0])
(def turn [-3 -1 -3 -4 -3 -4 3 -4 3 -4 3 3 3 3 1 1 3 3 5 1])

(defn sketch [sol lay]
  (let [L (:L sol) by (:by lay) gx (:gx lay) gr (+ gx (dec (:gw lay)))
        px (fn [x] (+ gx (x->col lay L x)))
        sup (case (:type sol)
              :cant (lines gx by 1 wall)
              :fixed (into (lines gx by 1 wall) (lines gr by -1 wall))
              (into (lines gx by 1 pin) (lines (px (:s sol)) by 1 roller)))]
    (reduce (fn [out l]
              (let [a (px (:a l))]
                (case (:k l)
                  :p (let [[t y] (if (neg? (:v l)) [0 2] [(dec by) (- by 3)])]
                       (into out [[:line a 0 a (dec by)] [:line (- a 2) y a t] [:line (+ a 2) y a t]]))
                  :m (into out (lines a by (if (pos? (:v l)) 1 -1) turn))
                  :w (let [b (px (:b l)) top (- by 6) n (max 1 (quot (- b a) 5))]
                       (into (conj out [:line a top b top])
                             (map (fn [i] (let [x (+ a (quot (* (- b a) i) n))] [:line x top x (dec by)])) (range (inc n))))))))
            (into [[:fill gx by (:gw lay) 2]] sup) (:loads sol))))

(defn- join [cs rs]
  (let [n (count cs) c (fn [i] (nth cs i)) r (fn [i] (nth rs i))]
    (loop [i 2 a 0 out []]
      (cond (> i n) out
        (= i n) (if (> n 1) (conj out [:line (c a) (r a) (c (dec i)) (r (dec i))]) out)
        (= (* (- (c (dec i)) (c a)) (- (r i) (r (dec i)))) (* (- (r (dec i)) (r a)) (- (c i) (c (dec i)))))
        (recur (inc i) a out)
        :else (recur (inc i) (dec i) (conj out [:line (c a) (r a) (c (dec i)) (r (dec i))]))))))

(defn- row-fn [lo hi y0 h]
  (let [hi (max 1 hi) lo (min -1 lo) span (- hi lo) inner (- h 6)]
    (fn [v] (long (+ y0 2 (- inner (quot (*' (- v lo) inner) span)))))))

(def diag-names ["V" "M" "D"])

(defn- diagram [m lay k y0 h]
  (let [sol (:sol m) pts (diagram-points sol k) vs (map second pts)
        row (row-fn (reduce min 0 vs) (reduce max 0 vs) y0 h)
        L (:L sol) gx (:gx lay)
        axis (row 0)]
    (-> [[:text 1 (+ y0 (quot (- h 7) 2)) (nth diag-names k) {:font :small}]
         [:line gx axis (+ gx (dec (:gw lay))) axis]]
        (into (join (mapv (fn [[x _]] (+ gx (x->col lay L x))) pts) (mapv (fn [[_ v]] (row v)) pts))))))

(def diag-kinds [:force :mom :defl])

(defn readout [m lay]
  (let [sol (:sol m) x (:cur m) n (:cols lay)
        vals [(v-at sol x (< x (:L sol))) (m-at sol x (zero? x)) (defl-um sol x)]
        part (fn [k long?] (let [kd (nth diag-kinds k) b (nth vals k)]
                             (str (nth diag-names k) "=" (if long? (qty m kd b) (fmt-sig (show m kd b))))))
        xs (str "X=" (fmt-sig (show m :len x)))
        fit (fn [a b] (if (<= (count a) n) a b))]
    (if (:big lay)
      [(fit (str xs " " (u m :len) "  " (part 0 true)) (str xs "  " (part 0 false)))
       (fit (str (part 1 true) "  " (part 2 true)) (str (part 1 false) "  " (part 2 false)))]
      [(fit (str xs " " (part (:diag m) true)) (str xs " " (part (:diag m) false)))])))

(defn- draw-plot [m lay]
  (if (nil? (:sol m))
    (-> (into [[:clear]] (header m lay)) (into (footer lay (or (:err m) ""))))
    (let [sol (:sol m) gx (:gx lay) c (x->col lay (:L sol) (:cur m))
          strips (if (:big lay)
                   (map (fn [k] [k (+ (:d0 lay) (* k (:dh lay)))]) [0 1 2])
                   [[(:diag m) (:d0 lay)]])
          lines (readout m lay)
          fy (:fy lay)]
      (-> [[:clear]]
          (into (sketch sol lay))
          (into (mapcat (fn [[k y0]] (diagram m lay k y0 (:dh lay))) strips))
          (conj [:invert (+ gx c) (:d0 lay) 1 (- fy (:d0 lay))])
          (conj [:fill 0 fy (:w lay) (:foot lay)])
          (into (map-indexed (fn [i s] [:text 1 (+ fy 1 (* 8 i)) (clip s (:cols lay)) {:font :small :ink :white}]) lines))))))

;; ---- drawing: results

(defn result-rows [m]
  (if (nil? (:sol m))
    [[(or (:err m) "") ""]]
    (let [sol (:sol m) ex (:ex m)
          f (fn [b] (qty m :force b))
          mo (fn [b] (qty m :mom b))
          at (fn [v [x]] (let [a (str v " @" (fmt-sig (show m :len x)))] [(str a " " (u m :len)) a v]))
          [[_ ra] rb] (:R sol)
          d (second (:d ex))
          ratio (if (zero? d) "-" (str "L/" (quot (*' 1000 (if (= :cant (:type sol)) (* 2 (:L sol)) (:L sol))) (abs d))))]
      (vec (concat
            [["RA" (f (div-round ra 1000))]]
            (when rb [["RB" (f (div-round (second rb) 1000))]])
            (when (#{:cant :fixed} (:type sol)) [["MA" (mo (:m0 sol))]])
            (when (= :fixed (:type sol)) [["MB" (mo (:m1 sol))]])
            [["V MAX" (at (f (second (:v ex))) (:v ex))]]
            (when (:mpos ex) [["M+ MAX" (at (mo (second (:mpos ex))) (:mpos ex))]])
            (when (:mneg ex) [["M- MAX" (at (mo (second (:mneg ex))) (:mneg ex))]])
            [["D MAX" (at (qty m :defl d) (:d ex))]
             ["SPAN/D" ratio]
             ["E" (qty m :e (:E sol))]
             ["I" (qty m :i (:I sol))]])))))

(defn- draw-results [m lay]
  (-> (into [[:clear]] (header m lay))
      (into (list-rows lay (result-rows m) (:rrow m)))
      (into (footer lay (str (type-names (:type m)) " " (:name (get sections (:sec m))) " " (u m :name))))))

;; ---- drawing: the key map

(def key-map
  ["SHIFT 1-4  SCREENS" "SHIFT 5  US/SI" "L WHEEL 8 2  ROW" "R WHEEL + -  CHANGE" "0-9 . =  TYPE, SET"
   "( ) CLICK  LOAD FIELD" "DEL  DROP LOAD" "PLOT: 4 6 MOVE, R JUMP"])

(defn- draw-map [lay]
  (let [e (if (>= (:h lay) 100) 3 0)
        fit (max 1 (quot (- (:h lay) 10 e e) 9))]
    (into [[:clear] [:fill e e (- (:w lay) e e) 9] [:text (quot (:w lay) 2) (inc e) "KEYS" {:align :center :ink :white :font :small}]]
          (map-indexed (fn [i s] [:text (inc e) (+ 11 e (* 9 i)) (clip s (:cols lay)) {:font :small}]) (take fit key-map)))))

(defn draw [m screen]
  (let [lay (layout (or screen (:scr m)))]
    (if (showing-map? m)
      (draw-map lay)
      (case (:screen m)
        :beam (draw-beam m lay)
        :loads (draw-loads m lay)
        :plot (draw-plot m lay)
        :results (draw-results m lay)
        [[:clear]]))))

;; ---- the demo

(def demo-script
  (vec (concat (repeat 6 :k/d6) [nil :k/add nil nil :k/add nil nil :k/add nil nil :k/eq nil nil :k/eq nil nil :k/eq nil]
               (apply concat (repeat 3 [:k/shift :k/d1 nil :k/add nil :k/shift :k/d3 nil nil :k/add nil :k/add nil nil]))
               [:k/shift :k/d2 nil :k/add nil :k/add nil :k/sub nil :k/sub nil :k/shift :k/d4 nil nil nil nil
                :k/shift :k/d1 nil :k/add nil :k/shift :k/d3 nil nil])))

(defn demo [m cx]
  (let [t (quot (:now cx) 300) n (count demo-script)]
    (when (even? t) (nth demo-script (mod (quot t 2) n)))))

(defapp beam
  {:id :plisp/beam :name "Beam" :version 1 :demo-every 150 :screen :stretch
   :help {:lines ["L WHEEL  ROW, MOVE" "R WHEEL  CHANGE, JUMP" "TYPE A NUMBER, =" "SHIFT 1-4  SCREENS" "HOLD SHIFT  KEYS"] :theme :light}
   :keys {:wheel "L row, R change" [:d8 :d2] "Plot: diagram" [:d4 :d6] "Plot: move"
          [:open :close] "Loads: field" [:add :sub] "change" [:click :eq] "set, add, next"
          [:d0 :d1 :d3 :d5 :d7 :d9 :dot] "type a number" :del "back, drop load" :shift "hold: key map"}
   :requires #{:display/at-least-128x32} :input #{:raw}
   :store {:beam/beam 512}}
  :init init :update update-fn :view draw :demo demo :subs subscriptions)
