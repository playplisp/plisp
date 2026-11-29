(ns plisp.converter-test
  "Converter: the arithmetic, typing, swapping, keeping and the saved settings."
  (:require [clojure.test :refer [deftest is]]
            [plisp.converter :as c]
            [plisp.screen-fit :as fit]))

(defn- start [] (assoc (first (c/init {:now 0})) :hold false))
(defn- run [m & evs] (reduce (fn [m e] (first (c/update-fn m e {:now 0}))) m evs))
(defn- k [x] [:key x])
(defn- typed [m s] (apply run m (map (fn [ch] (k (if (= ch \.) :k/dot (keyword "k" (str "d" ch))))) s)))
(defn- ans [sel imp? s] (c/answer-text (get c/pairs sel) imp? (c/parse s)))

(deftest numbers
  (is (= 125000 (c/parse "12.5")))
  (is (= 2500 (c/parse ".25")))
  (is (= -30000 (c/parse "-3")))
  (is (nil? (c/parse "")))
  (is (= "25.4" (c/number-text 254000)))
  (is (= "0.0394" (c/number-text 394)))
  (is (= "1609.3" (c/number-text 16093440)))
  (is (= "-40" (c/number-text -400000))))

(deftest every-pair
  (is (= "25.4 mm" (ans 0 true "1")))
  (is (= "1 in" (ans 0 false "25.4")))
  (is (= "0.3048 m" (ans 1 true "1")))
  (is (= "3.2808 ft" (ans 1 false "1")))
  (is (= "1.6093 km" (ans 2 true "1")))
  (is (= "26.22 mi" (ans 2 false "42.195")))
  (is (= "100 C" (ans 3 true "212")))
  (is (= "-40 F" (ans 3 false "-40")))
  (is (= "98.6 F" (ans 3 false "37")))
  (is (= "236.59 ml" (ans 4 true "1")))
  (is (= "1.0144 cups" (ans 4 false "240")))
  (is (= "2.0525 mm 3.3088 mm2" (ans 5 true "12")))
  (is (= "AWG 0 to 40" (ans 5 true "41")))
  (is (= "AWG 14" (ans 5 false "1.6")))
  (is (= "0.07 to 9 mm" (ans 5 false "20"))))

(deftest typing-and-swapping
  (let [m (typed (start) "12.5")]
    (is (= "12.5" (:in m)))
    (is (= "12.5" (:in (typed m "."))) "one point")
    (is (= "12.5123" (:in (typed m "1234"))) "four places at most")
    (is (= "12." (:in (run m (k :k/del)))))
    (is (= "-12.5" (:in (run m (k :k/sub)))))
    (is (false? (:imp? (run m (k :k/spc)))))
    (is (= 1 (:sel (run m [:wheel/turn -1 :right]))) "down is the next pair")
    (is (= 5 (:sel (run m (k :k/open)))))))

(deftest keep-and-look-back
  (let [m (run (typed (start) "2") (k :k/eq))
        [_ fx] (c/update-fn (typed (start) "2") (k :k/eq) {:now 0})]
    (is (:kept m))
    (is (= [[0 true 20000]] (:log m)))
    (is (= [[:store/put :converter/log {:v 1 :log [[0 true 20000]]}]] fx))
    (is (= "3" (:in (typed m "3"))) "typing after a keep starts a new number")
    (let [m2 (run (typed (run (typed m "3") (k :k/eq)) "") [:wheel/turn 1 :left])]
      (is (= 1 (:at m2)) "up from a kept answer: the newest kept")
      (is (= 0 (:at (run m2 [:wheel/turn 5 :left]))) "stops at the oldest")
      (is (nil? (:at (run m2 [:wheel/turn -1 :left]))) "down past the newest: back")
      (is (= "2" (:in (run m2 [:wheel/turn 1 :left] [:wheel/click]))) "a click uses it"))))

(deftest settings
  (let [m (run (start) (k :k/spc) (k :k/mplus))
        [_ fx] (c/update-fn m [:app/suspend] {:now 0})]
    (is (= [[:store/put :converter/prefs {:v 1 :sel 0 :imp false}]] fx))
    (let [m2 (first (c/init {:now 0 :saved {:converter/prefs {:v 1 :sel 3 :imp false}
                                           :converter/log {:v 1 :log [[0 true 1] "bad" [9 true 1]]}}}))]
      (is (= [3 false false] [(:sel m2) (:imp? m2) (:start m2)]))
      (is (= [[0 true 1]] (:log m2))))))

(deftest hold-shift-for-the-map
  (let [m (run (start) [:key :k/shift])]
    (is (= {:timer 400} (c/subscriptions m)))
    (is (c/showing-map? (first (c/update-fn m [:timer] {:now 400}))))))

(deftest the-demo-keeps-answers
  (let [n (loop [m (first (c/init {:now 0})) now 0 i 0]
            (if (= i 300) (count (:log m))
                (let [cx {:now now :rand (mod (* i 613) 1000) :late m}
                      p (c/demo m cx)
                      e (cond (= p :click) [:wheel/click] p [:key p] :else [:timer])]
                  (recur (first (c/update-fn m e cx)) (+ now 500) (inc i)))))]
    (is (<= 8 n))))

(deftest review-findings
  (is (= [] (:log (first (c/init {:now 0 :saved {:converter/log {:v 1 :log [[2 true 10000000000000000]]}}}))))
      "a number no one can type is not loaded")
  (let [m (assoc (start) :sel 5 :imp? false)
        ins (loop [m m now 0 i 0 seen []]
              (if (= i 20) seen
                  (let [cx {:now now :rand 500 :late m}
                        p (c/demo m cx)
                        e (cond (= p :click) [:wheel/click] p [:key p] :else [:timer])
                        m2 (first (c/update-fn m e cx))]
                    (recur m2 (+ now 500) (inc i) (conj seen (count (:log m2)))))))]
    (is (pos? (last ins)) "the demo keeps an answer on the mm to AWG side")))

(deftest stretches-to-160x120-and-200x120
  ;; SCR1-T3 (CADR-0197): every view fits each screen, for every pair; the rule and the answer reach
  ;; the right edge, and the kept answer's bar spans the screen.
  (let [kept (run (typed (start) "2") (k :k/eq))
        looking (run (typed (run (typed kept "3") (k :k/eq)) "") [:wheel/turn 1 :left])
        long (typed (start) "99999.9999")
        mapm (first (c/update-fn (run (start) [:key :k/shift]) [:timer] {:now 400}))]
    (doseq [scr fit/screens
            m (concat [(start) kept looking mapm]
                      (for [sel (range (count c/pairs)) imp? [true false]] (assoc long :sel sel :imp? imp?)))]
      (is (= [] (fit/outside (c/draw m scr) scr)) (str (:w scr) "x" (:h scr) " pair " (:sel m))))
    (doseq [{:keys [w] :as scr} fit/screens]
      (is (some #{[:line 0 11 (dec w) 11]} (c/draw (start) scr)))
      (is (some #(and (= :text (first %)) (= (dec w) (second %)) (pos? (nth % 2))) (c/draw (start) scr)))
      (is (some #(and (= :invert (first %)) (= w (nth % 3))) (c/draw kept scr))))))
