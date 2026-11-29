(ns plisp.plot-test
  "Plot: the whole-number maths, the solvers, the wheels, the screens, Find and the demo."
  (:require [clojure.test :refer [deftest is]]
            [plisp.plot :as p]
            [plisp.screen-fit :as fit]))

(defn- start [] (first (p/init {:now 0})))
(defn- run [m & evs] (reduce (fn [m [ev now]] (first (p/update-fn m ev {:now now})))
                             m (map (fn [e] (if (number? (last e)) [(pop e) (last e)] [e 0])) evs)))
(defn- near? [want got tol] (<= (abs (- want got)) tol))
(defn- k [key] [:key key])
(defn- shifted [key] [[:key :k/shift] [:key/up :k/shift] [:key key]])

(deftest whole-number-maths
  (is (near? 0 (p/sin-m 0) 1))
  (is (near? 1000 (p/sin-m 1571) 2))
  (is (near? 500 (p/sin-m 524) 3))
  (is (near? -1000 (p/sin-m -1571) 2))
  (is (near? 0 (p/sin-m 3142) 3))
  (is (near? 1000 (p/cos-m 0) 2))
  (is (near? 1000 (p/sin-m (+ 1571 (* 10 6283))) 3) "folds big angles")
  (is (= 1414 (p/sqrt-m 2000)))
  (is (= 3000 (p/sqrt-m 9000)))
  (is (nil? (p/sqrt-m -1)))
  (is (nil? (p/f-at {:kind :inv :a 1000 :b 1000} 0)) "1/0 has no value")
  (is (= 2250 (p/f-at {:kind :sq :a 1000 :b 1000} 1500)))
  (is (= -8000 (p/f-at {:kind :cube :a 1000 :b 1000} -2000))))

(deftest numbers-print-short
  (is (= "1.25" (p/fmt 1250)))
  (is (= "-0.5" (p/fmt -500)))
  (is (= "3" (p/fmt 3000)))
  (is (= "0" (p/fmt 0)))
  (is (= "-0.007" (p/fmt -7)))
  (is (= "--" (p/fmt nil))))

(deftest labels-are-clojure
  (is (= "(* x x)" (p/label {:kind :sq :a 1000 :b 1000})))
  (is (= "(* 2 (sin x))" (p/label {:kind :sin :a 2000 :b 1000})))
  (is (= "(cos (* 0.5 x))" (p/label {:kind :cos :a 1000 :b 500})))
  (is (= "=" (p/label nil))))

(deftest solvers
  (let [sin {:kind :sin :a 1000 :b 1000} sq {:kind :sq :a 1000 :b 1000}]
    (is (near? 3142 (p/root sin 2500 4000) 3))
    (is (near? 3142 (p/root sin 4000 2500) 3) "bounds in either order")
    (is (nil? (p/root sq 500 2000)) "no sign change: no root")
    (is (near? 1571 (p/extreme sin 500 2500 -1) 5) "max of sin")
    (is (near? -1571 (p/extreme sin -2500 -500 1) 5) "min of sin")
    (is (near? 0 (p/extreme sq -1000 1500 1) 3) "min of x^2")))

(deftest opens-on-trace-with-x-squared
  (let [m (start)]
    (is (= :trace (:screen m)))
    (is (= 2 (count (:pts m))) "f1 and f2 are on")
    (is (= 128 (count (second (first (:pts m))))))
    (is (some (fn [c] (and (= :text (first c)) (= "F1 X=1.25 Y=1.562" (nth c 3)))) (p/draw m nil)))))

(deftest left-moves-right-zooms
  (let [m (start) cw (quot 8000 127)]
    (is (= (+ 1250 (* 3 cw)) (:cx (run m [:wheel/turn 3 :left]))) "left wheel moves the cursor")
    (is (= (:cx m) (:cx (run m [:wheel/turn 1 :right]))) "zoom keeps the cursor")
    (let [z (:view (run m [:wheel/turn 1 :right]))]
      (is (< (- (:x1 z) (:x0 z)) 8000) "right wheel up zooms in")
      (is (< (:x0 z) 1250 (:x1 z)) "about the cursor"))
    (is (> (- (:x1 (:view (run m (k :k/sub)))) (:x0 (:view (run m (k :k/sub))))) 8000) "- zooms out")
    (is (= (:view m) (:view (run m [:wheel/turn 1 :right] [:wheel/click :right]))) "right click goes back")
    (let [far (run m [:wheel/turn 100 :left])]
      (is (<= (:x0 (:view far)) (:cx far) (:x1 (:view far))) "the window follows the cursor"))))

(deftest plot-pans-and-zooms-about-the-centre
  (let [m (run (start) [:key :k/shift] [:key/up :k/shift] (k :k/d2))]
    (is (= :plot (:screen m)))
    (is (= -3504 (:x0 (:view (run m [:wheel/turn 1 :left])))) "8 columns a detent")
    (let [v (:view (run m [:wheel/turn 1 :right]))] (is (= [-3200 3200] [(:x0 v) (:x1 v)])))
    (is (= :trace (:screen (run m [:wheel/click :left]))) "click goes to Trace")))

(deftest shift-digit-opens-each-screen
  (doseq [[d s] [[:k/d1 :fns] [:k/d2 :plot] [:k/d3 :trace] [:k/d4 :table] [:k/d5 :view]]]
    (is (= s (:screen (apply run (start) (shifted d)))))
    (is (vector? (p/draw (apply run (start) (shifted d)) nil))))
  (is (= :trace (:screen (run (start) (k :k/d4)))) "4 alone moves, it does not switch"))

(deftest find-max-between-two-clicks
  (let [m (apply run (start) (concat [(k :k/d8)] (shifted :k/d8)))
        cw (quot 8000 127)]
    (is (= 1 (:fn m)) "8 moved to f2 (sin)")
    (is (= :max (:kind (:find m))))
    (let [m (run m [:wheel/turn -8 :left] [:wheel/click :left] [:wheel/turn 16 :left])
          m2 (run m [:wheel/click :left])]
      (is (= 1 (count (:b (:find m)))))
      (is (nil? (:find m2)))
      (is (near? 1571 (:cx m2) 5))
      (is (= "MAX X=1.57" (subs (:msg m2) 0 10))))
    (let [m (apply run (start) (shifted :k/d6))
          m (run m [:wheel/click :left] [:wheel/turn 4 :left] [:wheel/click :left])]
      (is (= "NO ROOT THERE" (:msg m)) "x^2 does not cross between them"))))

(deftest fns-edit-toggle-and-redraw
  (let [m (apply run (start) (shifted :k/d1))]
    (is (= :fns (:screen m)))
    (is (= 1 (count (:pts (run m (k :k/eq))))) "= turns f1 off")
    (let [m (run m (k :k/d6) (k :k/add) (k :k/mul))]
      (is (= {:kind :cube :a 1500 :b 2000} (first (:fns m))))
      (is (= "(* 1.5 (* (* 2 x) (* 2 x) (* 2 x)))" (p/label (first (:fns m))))))
    (let [m (run m [:wheel/turn -3 :left] (k :k/eq))]
      (is (= 3 (:row m)))
      (is (= {:kind :x :a 1000 :b 1000} (nth (:fns m) 3)) "= on an empty row makes y = x"))
    (is (nil? (first (:fns (run m (k :k/del))))))))

(deftest view-presets
  (let [m (apply run (start) (shifted :k/d5))]
    (is (= 1 (:preset m)) "SQUARE is picked first")
    (let [v (:view (run m (k :k/eq)))] (is (near? (* 127 (- (:y1 v) (:y0 v))) (* 63 (- (:x1 v) (:x0 v))) 254)))
    (is (= -10000 (:x0 (:view (run m [:wheel/turn 1 :left] (k :k/eq))))) "STANDARD")
    (let [v (:view (run m [:wheel/turn -2 :left] (k :k/eq)))] (is (> (:y1 v) 15000) "FIT reaches x^2 at 4"))
    (is (= (:view m) (:view (run m (k :k/eq) [:wheel/turn -3 :left] (k :k/eq)))) "BACK")))

(deftest table-rows
  (let [m (apply run (start) (shifted :k/d4))
        texts (set (keep (fn [c] (when (= :text (first c)) (nth c 3))) (p/draw m nil)))]
    (is (contains? texts "2.25"))
    (is (contains? texts "0.479"))
    (is (= 2 (:trow (run m [:wheel/turn -2 :left]))))))

(deftest draw-stays-in-budget
  (doseq [m [(start) (run (start) [:wheel/turn -10 :right])
             (apply run (run (apply run (start) (shifted :k/d1)) [:wheel/turn -2 :left] (k :k/eq) [:wheel/turn -1 :left] (k :k/eq))
                    (shifted :k/d2))]]
    (let [cmds (p/draw m nil)
          n (reduce + (map (fn [c] (if (= :group (first c)) (- (count c) 2) 1)) cmds))]
      (is (< n 500) (str "draw commands: " n)))))

(deftest shift-held-shows-keys
  (let [m (run (start) [:key :k/shift 1000])]
    (is (not (p/showing-map? m)))
    (is (= {:timer 1400} (p/subscriptions m)))
    (is (p/showing-map? (run m [:timer 1400])))))

(deftest the-demo-presses-only-declared-keys-and-runs
  (let [declared #{:k/d1 :k/d2 :k/d3 :k/d4 :k/d5 :k/d6 :k/d7 :k/d8 :k/add :k/sub :k/eq :k/mul :k/div :k/del :k/shift :click}]
    (is (every? (fn [x] (or (nil? x) (declared x))) p/demo-script)))
  (let [m (loop [t 0 m (start) held nil]
            (if (> t 60000)
              m
              (let [want (p/demo m {:now t :rand 0})
                    m (if (and held (not= held want)) (first (p/update-fn m [:key/up held] {:now t})) m)
                    m (if (and want (not= held want)) (first (p/update-fn m [:key want] {:now t})) m)]
                (p/draw m nil)
                (recur (+ t 150) m want))))]
    (is (map? m))))

(deftest no-overflow-far-out
  (let [big {:kind :cube :a 20000 :b 16000}]
    (is (nil? (p/f-at big 1000000)) "past the edge: a break, not a crash")
    (is (nil? (p/f-at {:kind :cube :a 1000 :b 1000} 18000000))))
  (let [m (apply run (start) (shifted :k/d2))
        m (reduce (fn [m _] (first (p/update-fn m [:wheel/turn -1 :right] {:now 0}))) m (range 60))
        m (reduce (fn [m _] (first (p/update-fn m [:wheel/turn 4 :left] {:now 0}))) m (range 200))]
    (is (<= (:x1 (:view m)) 1000000) "the window stays inside")
    (is (vector? (p/draw m nil)))))

(deftest the-tabs-fit
  (let [m (apply run (start) (shifted :k/d5))
        inv (first (filter (fn [c] (= :invert (first c))) (p/draw m nil)))]
    (is (<= (+ (nth inv 1) (nth inv 3)) 128) "VIEW's tab ends on the screen")))

(deftest readouts-round-never-cut
  (is (= "F1 X=-12.35 Y=152.4" (p/readout "F1 " -12345 152399)) "rounded, not cut")
  (is (= "F1 X=1.25 Y=1.562" (p/readout "F1 " 1250 1562)))
  (is (<= (count (p/readout "MAX " -999999 999999999)) 21)))

(deftest curves-merge-straight-runs
  (is (= [[:line 0 10 127 10]] (p/curve [] (vec (repeat 128 10)) false)) "a flat line is one segment")
  (is (= [[:line 0 0 63 63]] (p/curve [] (vec (concat (range 64) (repeat 64 nil))) false)) "a break ends it")
  (is (= [[:line 0 5 2 5] [:line 2 5 4 7]] (p/curve [] (vec (concat [5 5 5 6 7] (repeat 123 nil))) false)))
  (is (= 2 (count (p/curve [] (vec (concat (repeat 64 3) [100] (repeat 63 3))) false))) "a jump over the screen breaks")
  (is (= [[:line 0 62 1 63] [:line 1 63 2 64]] (p/curve [] (vec (concat [62 63 64 65] (repeat 124 nil))) false))
      "a step across the edge is its own segment; one wholly off it is not drawn"))

(deftest stretches-to-160x120-and-200x120
  ;; SCR1-T3 (CADR-0197): the plot samples one column a pixel of the screen it is given, and every
  ;; screen (Fns, Plot, Trace with Find, Table, View, the key map) fits it.
  (doseq [{:keys [w h] :as scr} fit/screens]
    (let [run* (fn [m & evs] (reduce (fn [m ev] (first (p/update-fn m ev {:now 0 :screen scr}))) m evs))
          m (first (p/init {:now 0 :screen scr}))
          finding (run* m [:key :k/shift] [:key/up :k/shift] (k :k/d7) (k :k/d4) [:wheel/click :left])
          tabs (for [d [:k/d1 :k/d2 :k/d3 :k/d4 :k/d5]] (apply run* m (shifted d)))
          mapm (assoc (run* m [:key :k/shift]) :now 1000)]
      (is (every? #(= w (count (second %))) (:pts m)) "one sample a column")
      (doseq [x (concat [m finding mapm] tabs)]
        (is (= [] (fit/outside (p/draw x scr) scr)) (str w "x" h " " (:screen x))))
      (let [cmds (p/draw m scr)]
        (is (some #{[:fill 0 (- h 8) w 8]} cmds) "Trace's readout bar spans the screen")
        (is (some #(and (= :line (first %)) (= (dec w) (nth % 3))) (rest (first (filter #(= :group (first %)) cmds))))
            "the x axis reaches the right edge"))
      (is (< 6 (count (filter #(= :text (first %)) (p/draw (nth tabs 3) scr)))) "more Table rows")
      (let [m2 (first (p/update-fn (first (p/init {:now 0})) [:timer] {:now 0 :screen scr}))]
        (is (= w (count (second (first (:pts m2))))) "a new screen size is sampled again")))))
