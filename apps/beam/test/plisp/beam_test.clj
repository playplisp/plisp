(ns plisp.beam-test
  "Beam: the solver against the textbook formulas (every support, every load), the units, the
  screens at 128 x 64, 160 x 120 and 200 x 120, typing, the store and the demo."
  (:require [clojure.test :refer [deftest is testing]]
            [plisp.beam :as b]))

;; Solver units: mm, N, N/m (= N/mm / 1000), N mm, MPa, mm4. Deflection um, + up.
(def E 200000)
(def I 100000000)
(def EI (* E I))
(def L 6000)

(defn- solve [type loads & [s]] (b/solve {:type type :L L :s (or s L) :E E :I I :loads loads}))
(defn- near? [want got tol] (<= (abs (- want got)) tol))
(defn- rel? [want got] (near? want got (max 1 (quot (abs want) 1000)))) ;; 0.1 %
(defn- reactions [sol] (mapv (fn [[x r]] [x (quot r 1000)]) (:R sol)))
(defn- um [n-mm3] (quot (* 1000 n-mm3) EI)) ;; EI v in N mm3 -> um

(deftest simply-supported
  (testing "centre point load: R = P/2, M = PL/4, d = PL^3/48EI"
    (let [P 10000 sol (solve :ss [{:k :p :v P :a 3000}]) ex (b/extremes sol)]
      (is (= [[0 5000] [6000 5000]] (reactions sol)))
      (is (= [3000 (quot (* P L) 4)] (:mpos ex)))
      (is (nil? (:mneg ex)))
      (is (= 3000 (first (:d ex))))
      (is (rel? (- (um (quot (* P L L L) 48))) (second (:d ex))))))
  (testing "full UDL: M = wL^2/8, d = 5wL^4/384EI"
    (let [w 10000 ;; N/m = 10 N/mm = 10 kN/m
          sol (solve :ss [{:k :w :v w :a 0 :b L}]) ex (b/extremes sol)
          wmm 10]
      (is (= [[0 30000] [6000 30000]] (reactions sol)))
      (is (= [3000 (quot (* wmm L L) 8)] (:mpos ex)))
      (is (rel? (- (um (quot (* 5 wmm L L L L) 384))) (second (:d ex))))))
  (testing "off-centre point load: d max = P b (L^2-b^2)^1.5 / (9 sqrt3 L EI) at sqrt((L^2-b^2)/3)"
    (let [P 9000 a 4000 bb 2000 sol (solve :ss [{:k :p :v P :a a}]) ex (b/extremes sol)]
      (is (= [[0 3000] [6000 6000]] (reactions sol)))
      (is (= [4000 (quot (* P a bb) L)] (:mpos ex)))
      ;; x = sqrt((36e6 - 4e6)/3) = 3265.99 mm; d = 9000*2000*(32e6)^1.5/(9*1.7320508*6000*2e13)
      (is (near? 3266 (first (:d ex)) 3))
      (is (near? -1742 (second (:d ex)) 2) "-1.7418 mm")))
  (testing "a couple C at the left end: R = C/L, d max = C L^2 / (9 sqrt3 EI)"
    (let [C 12000000 sol (solve :ss [{:k :m :v C :a 0}]) ex (b/extremes sol)]
      (is (= [[0 -2000] [6000 2000]] (reactions sol)))
      ;; 12e6 * 36e6 / (9 * 1.7320508 * 2e13) = 1.3856 mm; clockwise at A sags the span... or hogs
      (is (rel? 1386 (abs (second (:d ex)))))
      (is (near? (quot (* 6000 4226) 10000) (first (:d ex)) 3) "at L (1 - 1/sqrt 3)"))))

(deftest cantilever
  (testing "end load: R = P, M = -PL, d = PL^3/3EI"
    (let [P 2000 sol (solve :cant [{:k :p :v P :a L}]) ex (b/extremes sol)]
      (is (= [[0 2000]] (reactions sol)))
      (is (= (- (* P L)) (:m0 sol)))
      (is (= [0 (- (* P L))] (:mneg ex)))
      (is (= [L (- (um (quot (* P L L L) 3)))] (:d ex)))))
  (testing "UDL: M = -wL^2/2, d = wL^4/8EI"
    (let [sol (solve :cant [{:k :w :v 1000 :a 0 :b L}]) ex (b/extremes sol)]
      (is (= (- (quot (* L L) 2)) (:m0 sol)))
      (is (rel? (- (um (quot (* L L L L) 8))) (second (:d ex))))))
  (testing "end couple: M = C everywhere, d = CL^2/2EI"
    (let [C 5000000 sol (solve :cant [{:k :m :v C :a L}]) ex (b/extremes sol)]
      (is (= [[0 0]] (reactions sol)))
      (is (rel? (um (quot (* C L L) 2)) (abs (second (:d ex))))))))

(deftest fixed-fixed
  (testing "centre point load: M ends = -PL/8, M centre = PL/8, d = PL^3/192EI"
    (let [P 10000 sol (solve :fixed [{:k :p :v P :a 3000}]) ex (b/extremes sol)]
      (is (= [[0 5000] [6000 5000]] (reactions sol)))
      (is (near? (- (quot (* P L) 8)) (:m0 sol) 2))
      (is (near? (- (quot (* P L) 8)) (:m1 sol) 2))
      (is (near? (quot (* P L) 8) (second (:mpos ex)) 2))
      (is (rel? (- (um (quot (* P L L L) 192))) (second (:d ex))))))
  (testing "UDL: M ends = -wL^2/12, centre wL^2/24, d = wL^4/384EI"
    (let [sol (solve :fixed [{:k :w :v 10000 :a 0 :b L}]) ex (b/extremes sol)]
      (is (near? (- (quot (* 10 L L) 12)) (:m0 sol) 2))
      (is (near? (quot (* 10 L L) 24) (second (:mpos ex)) 3))
      (is (rel? (- (um (quot (* 10 L L L L) 384))) (second (:d ex))))))
  (testing "off-centre point load: M A = -Pab^2/L^2, M B = -Pa^2b/L^2, R A = Pb^2(3a+b)/L^3"
    (let [P 9000 a 2000 bb 4000 sol (solve :fixed [{:k :p :v P :a a}])]
      (is (near? (- (quot (* P a bb bb) (* L L))) (:m0 sol) 2))
      (is (near? (- (quot (* P a a bb) (* L L))) (:m1 sol) 2))
      (is (near? (quot (* P bb bb (+ (* 3 a) bb)) (* L L L)) (second (first (reactions sol))) 1)))))

(deftest overhang
  (testing "load at the tip of the overhang: RB = P(a+c)/a, RA = -Pc/a, tip d = Pc^2(a+c)/3EI"
    (let [P 3000 a 4000 c 2000 sol (solve :over [{:k :p :v P :a L}] a) ex (b/extremes sol)]
      (is (= [[0 -1500] [4000 4500]] (reactions sol)))
      (is (= [4000 (- (* P c))] (:mneg ex)))
      (is (= L (first (:d ex))))
      (is (rel? (- (um (quot (* P c c (+ a c)) 3))) (second (:d ex))))))
  (testing "a simply supported span is an overhang of zero"
    (let [loads [{:k :p :v 4000 :a 1000} {:k :w :v 3000 :a 2000 :b 5000}]]
      (is (= (:ev (solve :ss loads)) (:ev (solve :over loads L)))))))

(deftest superposition
  (let [p [{:k :p :v 7000 :a 1500}] w [{:k :w :v 4000 :a 3000 :b 6000}] mo [{:k :m :v -2000000 :a 4500}]
        d (fn [type loads x] (b/defl-um (solve type loads) x))]
    (doseq [type [:ss :cant :fixed]]
      (is (near? (+ (d type p 2500) (d type w 2500) (d type mo 2500)) (d type (concat p w mo) 2500) 2)
          (str type ": the deflections add")))))

(deftest units
  (testing "US to solver units and back"
    (is (= 6096 (b/to-base :us :len 20000)) "20 ft = 6096 mm")
    (is (= 44482 (b/to-base :us :force 10000)) "10 kip = 44482 N")
    (is (= 14594 (b/to-base :us :dist 1000)) "1 kip/ft = 14594 N/m")
    (is (= 199948 (b/to-base :us :e 29000000)) "29000 ksi = 199948 MPa")
    (is (= 84911211 (b/to-base :us :i 204000)) "204 in4")
    (is (= 1000 (b/from-base :us :defl 25400)) "25.4 mm = 1 in")
    (is (= 10000 (b/from-base :us :force 44482)))
    (is (= 1000 (b/from-base :us :mom 1355818)) "1 kip-ft"))
  (testing "a W12X26 over 20 ft with 1 kip/ft: wL^2/8 = 50 kip-ft, 5wL^4/384EI = 0.6085 in"
    (let [m (first (b/init {:now 0}))
          m (assoc m :loads [{:k :w :v 1000 :a 0 :b 20000}] :sec 3 :e 29000000 :i 204000)
          m (#'b/fresh m) ex (:ex m)]
      (is (near? 50000 (b/from-base :us :mom (second (:mpos ex))) 2))
      ;; 5 * (1/12) kip/in * 240^4 / (384 * 29000 * 204) = 0.6085 in
      (is (near? -609 (b/from-base :us :defl (second (:d ex))) 1)))))

;; ---- the app

(defn- start
  ([] (start {:w 128 :h 64}))
  ([scr] (first (b/init {:now 0 :screen scr}))))
(defn- run [m & evs] (reduce (fn [m [ev now]] (first (b/update-fn m ev {:now now})))
                             m (map (fn [e] (if (number? (last e)) [(pop e) (last e)] [e 0])) evs)))
(defn- k [key] [:key key])
(defn- shifted [key] [[:key :k/shift] [:key/up :k/shift] [:key key]])
(defn- texts [cmds] (keep (fn [c] (when (= :text (first c)) (nth c 3))) cmds))
(defn- has-text? [cmds s] (some (fn [t] (= t s)) (texts cmds)))

(def screens [{:w 128 :h 64} {:w 160 :h 120} {:w 200 :h 120}])

(deftest opens-on-the-plot-of-a-loaded-beam
  (let [m (start)]
    (is (= :plot (:screen m)))
    (is (nil? (:err m)))
    (is (= 2 (count (:loads m))))
    (is (= [0 20000] (mapv (fn [[x _]] (b/from-base :us :len x)) (:R (:sol m)))))
    (is (every? true? (map (fn [want [_ r]] (near? want (b/from-base :us :force (quot r 1000)) 2)) [14000 16000] (:R (:sol m))))
        "RA 14 kip, RB 16 kip")))

(deftest every-screen-fits-every-size
  (doseq [scr screens
          s [:beam :loads :plot :results]
          type [:ss :cant :fixed :over]]
    (let [m (-> (start scr) (assoc :type type :screen s) (#'b/fresh))
          cmds (b/draw m scr)
          flat cmds]
      (is (< (count cmds) 512) (str s " " type " " scr ": under 512 commands"))
      (is (every? (fn [t] (<= (count t) 64)) (texts cmds)))
      (is (every? (fn [c] (or (not= :text (first c)) (<= (* 6 (count (nth c 3))) (:w scr))))
                  (filter vector? flat))
          (str s " " type " " scr ": every text fits across")))))

(deftest the-big-screen-shows-three-diagrams
  (let [m (start {:w 200 :h 120}) cmds (b/draw m {:w 200 :h 120})]
    (is (every? (fn [n] (has-text? cmds n)) ["V" "M" "D"]))
    (is (= 2 (count (b/readout m (b/layout {:w 200 :h 120})))))
    (let [small (b/draw (start) {:w 128 :h 64})]
      (is (has-text? small "M") "128 x 64 shows one, the moment first")
      (is (not (has-text? small "V"))))))

(deftest the-cursor-moves-and-jumps
  (let [m (start)]
    (is (= 0 (:cur m)))
    (is (pos? (:cur (run m [:wheel/turn 1 :left]))) "left wheel moves it one column")
    (is (= 3128 (:cur (run m [:wheel/turn 1 :right]))) "right wheel jumps to the next point: the largest deflection")
    (is (= 3658 (:cur (run m [:wheel/turn 2 :right]))) "then the largest moment")
    (is (= 6096 (:cur (run m [:wheel/turn -1 :right]))) "back from 0: the far end")
    (is (= 0 (:cur (run m [:wheel/turn -1 :left]))) "never past the end")
    (is (= 2 (:diag (run m (k :k/eq)))) "click shows the next diagram")))

(deftest the-beam-screen-changes-and-types
  (let [m (run (start) [:key :k/shift] [:key/up :k/shift] (k :k/d1))]
    (is (= :beam (:screen m)))
    (is (= :cant (:type (run m [:wheel/turn 1 :right]))) "support: simple to cantilever")
    (is (= :over (:type (run m [:wheel/turn -1 :right]))) "and back round to overhang")
    (let [m (run m [:wheel/turn -1 :left] (k :k/d2) (k :k/d5) (k :k/eq))]
      (is (= 25000 (:span m)) "type 25 = on the span")
      (is (nil? (:entry m))))
    (let [m (run m [:wheel/turn -1 :left] (k :k/d1) (k :k/dot) (k :k/d5) (k :k/del) (k :k/d2) (k :k/eq))]
      (is (= 1200 (:span m)) "DEL takes back a digit"))
    (testing "picking a section sets E and I; typing E makes it custom"
      (let [m (run m [:wheel/turn -2 :left] [:wheel/turn 1 :right])]
        (is (= "W21X44" (:name (get b/sections (:sec m)))))
        (is (= 843000 (:i m)))
        (let [m (run m [:wheel/turn -1 :left] (k :k/d1) (k :k/d0) (k :k/d0) (k :k/d0) (k :k/eq))]
          (is (= 0 (:sec m)))
          (is (= 1000000 (:e m))))))
    (testing "units: SHIFT 5 or the UNITS row; numbers convert"
      (let [m2 (run m [:key :k/shift] [:key/up :k/shift] (k :k/d5))]
        (is (= :si (:units m2)))
        (is (= 6096 (:span m2)) "20 ft = 6.096 m")
        (is (near? 199948 (:e m2) 1) "GPa thousandths")
        (is (= (:ex m) (:ex m2)) "the same beam")))))

(deftest the-loads-screen-edits-adds-and-drops
  (let [m (run (start) [:key :k/shift] [:key/up :k/shift] (k :k/d2))]
    (is (= :loads (:screen m)))
    (is (= 11000 (:v (first (:loads (run m [:wheel/turn 1 :right]))))) "10 kip, one step up")
    (let [m (run m (k :k/close) (k :k/d5) (k :k/eq))]
      (is (= 5000 (:a (first (:loads m)))) ") picks the next field, type the place"))
    (let [m (run m (k :k/open) [:wheel/turn 1 :right])]
      (is (= :w (:k (first (:loads m)))) "the kind field turns P to W"))
    (let [m (run m [:wheel/turn -2 :left] (k :k/eq))]
      (is (= 3 (count (:loads m))) "click on ADD adds a point load")
      (is (= {:k :p :v 5000 :a 10000} (peek (:loads m)))))
    (let [m (run m (k :k/del))]
      (is (= 1 (count (:loads m))) "DEL drops the load")
      (is (= :w (:k (first (:loads m))))))
    (let [m (run m (k :k/d3) (k :k/sub) (k :k/eq))]
      (is (= -3000 (:v (first (:loads m)))) "3 then -: an upward load"))
    (is (= 9000 (:v (first (:loads (run m (k :k/sub)))))) "- alone steps down")))

(deftest bad-input-says-why
  (let [m (-> (start) (assoc :span 0) (#'b/fresh))]
    (is (= "SPAN TOO SHORT" (:err m)))
    (is (has-text? (b/draw m {:w 128 :h 64}) "SPAN TOO SHORT"))))

(deftest it-keeps-the-beam
  (let [[m fx] (b/update-fn (start) [:wheel/turn 1 :right] {:now 0})
        m2 (run (start) [:key :k/shift] [:key/up :k/shift] (k :k/d2))
        [_ fx2] (b/update-fn m2 [:wheel/turn 1 :right] {:now 0})
        saved (second (rest (first fx2)))]
    (is (empty? fx) "moving the cursor saves nothing")
    (is (= :beam/beam (second (first fx2))))
    (is (= 11000 (:v (first (:loads (first (b/init {:now 0 :saved {:beam/beam saved}}))))))
        "the saved beam comes back")
    (is (= 2 (count (:loads (first (b/init {:now 0 :saved {:beam/beam {:v 9}}}))))) "a bad save is ignored")))

(deftest the-key-map
  (let [m (run (start) [:key :k/shift 0] [:timer 500])]
    (is (b/showing-map? m))
    (is (has-text? (b/draw m {:w 200 :h 120}) "KEYS"))))

(deftest the-demo-plays-without-error
  (doseq [scr screens]
    (loop [m (start scr) t 0 seen #{}]
      (if (> t 120000)
        (is (<= 3 (count seen)) (str scr ": the demo visits the screens"))
        (let [key (b/demo m {:now t})
              m (if key (first (b/update-fn m (if (= :click key) [:wheel/click :right] [:key key]) {:now t :screen scr})) m)
              m (if (and key (= key :k/shift)) (first (b/update-fn m [:key/up :k/shift] {:now t :screen scr})) m)]
          (is (< (count (b/draw m scr)) 512))
          (recur m (+ t 150) (conj seen (:screen m))))))))
