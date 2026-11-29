(ns plisp.resistor-test
  "The resistor checker: its values, its flow (the maintainer, 2026-11-24) and its saved list."
  (:require [clojure.test :refer [deftest is]]
            [plisp.resistor :as r]
            [plisp.screen-fit :as fit]))

(defn- start [] (assoc (first (r/init {})) :hold false))
(defn- run [m & evs] (reduce (fn [m ev] (first (r/update-fn m ev {}))) m evs))
(def ck [:wheel/click])
(def up [:wheel/turn 1 :left])
(def down [:wheel/turn -1 :right])
(defn- typed [m ds] (apply run m (mapcat (fn [d] [[:key (keyword "k" (str "d" d))] ck]) ds)))
(defn- make [m ds] (run (typed m ds) ck ck))

(deftest values
  (is (= ["4.7k" "5"] ((juxt r/ohms r/tolerance) [4 7 2 10 12])))
  (is (= ["22k" "1"] ((juxt r/ohms r/tolerance) [2 2 0 2 1])))
  (is (= "220" (r/ohms [2 2 0 0 1])))
  (is (= "1" (r/ohms [1 0 10 10 12])))
  (is (= "0.47" (r/ohms [4 7 11 10 12])))
  (is (= "1.05" (r/ohms [1 0 5 11 1])))
  (is (= "1.02k" (r/ohms [1 0 2 1 1])))
  (is (= "999" (r/ohms [9 9 9 0 1])))
  (is (= "1M" (r/ohms [1 0 5 10 12])))
  (is (= "999G" (r/ohms [9 9 9 9 1]))))

(deftest the-first-click-only-starts
  (let [m (first (r/init {}))]
    (is (= 0 (:i (run m ck))))
    (is (= 1 (:i (run m ck ck))))
    (is (= 2 (:cur (run m down))) "a turn starts and counts")))

(deftest a-double-tap-from-band-4-gives-a-4-band-result
  (let [m (typed (start) [4 7 2])]
    (is (= [3 10] [(:i m) (:cur m)]) "band 4 starts on gold")
    (is (= [4 12] ((juxt :i :cur) (run m ck))) "band 5 starts on none")
    (let [d (run m ck ck)]
      (is (= :done (:mode d)))
      (is (= [[4 7 2 10 12]] (:log d)))
      (is (= 0 (:i (run d ck))))
      (is (= [nil nil nil nil nil] (:bands (run d ck))) "a click starts a new resistor"))))

(deftest five-bands
  (let [m (run (typed (start) [2 2 0 2]) down ck)]
    (is (= [[2 2 0 2 1]] (:log m)))))

(deftest the-list
  (let [m (make (make (start) [1 1 1]) [2 2 2])
        e (run m up up)]
    (is (= [:look 1] ((juxt :mode :at) (run m up))) "the newest first, so it can be edited")
    (is (= [:look 0] ((juxt :mode :at) e)))
    (is (= [:look 0] ((juxt :mode :at) (run e up up))) "stops at the oldest")
    (is (= [:done 1] ((juxt :mode :at) (run e down down down))))
    (let [x (make (run e ck) [3])]
      (is (= :pick (:mode (run e ck))))
      (is (= [[1 1 1 10 12] [2 2 2 10 12]] (take 2 (:log (run e ck [:key :k/d3] ck ck ck ck ck))))
          "the old one stays")
      (is (= [3 1 1 10 12] (last (:log (run e ck [:key :k/d3] ck ck ck ck ck)))))
      (is (= :pick (:mode x)) "still picking: an edit goes through every band"))))

(deftest only-colors-that-exist
  (is (= [12] (r/choices [1 0 10 10 nil] 4)) "a gold band 3 is a 4-band resistor")
  (is (not (some #{12} (r/choices [1 0 2 0 nil] 4))) "black is no tolerance")
  (is (not (some #{0 9} (r/choices [1 0 11 nil nil] 3))))
  (is (= 1 (:cur (run (start) [:key :k/d0]))) "band 1 is never black")
  (is (= 9 (:cur (run (start) up))) "the colors go around")
  (doseq [a [1 9] b [0 9] c (range 12) d (r/choices [a b c] 3) e (r/choices [a b c d] 4)]
    (is (string? (r/tolerance [a b c d e])))
    (is (>= 7 (count (r/ohms [a b c d e]))))))

(deftest saves
  (let [m (typed (start) [4 7 2])
        [_ fx] (r/update-fn (run m ck) ck {})
        put (get-in fx [0 2])]
    (is (= [:store/put :resistor/log] (take 2 (first fx))))
    (is (= [[4 7 2 10 12]] (r/migrate put)))
    (is (= [] (r/migrate nil)))
    (is (= [] (r/migrate {:v 1 :log [[0 0 0 0 0] "x" [1 2] [1 nil 2 10 12]]})))
    (is (= 20 (count (:log (reduce (fn [m _] (run (make m [1 1 1]) ck)) (start) (range 25))))))
    (is (> 512 (count (pr-str {:v 1 :log (vec (repeat 20 [9 9 9 10 11]))}))))))

(deftest the-name-flies-and-lands
  (let [m (run (start) ck)]
    (is (= {:frames 20} (r/subscriptions m)))
    (is (= {:frames 0} (r/subscriptions (run m [:frame] [:frame] [:frame] [:frame]))))))

(deftest the-demo-keeps-making-resistors
  (let [end (loop [m (first (r/init {})) late [m m] n 0]
              (if (= n 60)
                m
                (let [k (r/demo m {:rand (* 37 n) :late (first late)})
                      m2 (cond (nil? k) m (= k :click) (run m ck) :else (run m [:key k]))]
                  (recur m2 [(second late) m2] (inc n)))))]
    (is (<= 3 (count (:log end))))))

(deftest every-screen-draws
  (let [s {:w 128 :h 64}
        m (make (start) [4 7 2])]
    (doseq [x [(first (r/init {})) (run (start) ck) m (run m up) (run m up [:app/resume])]]
      (is (every? vector? (r/draw x s))))))

(deftest the-key-map-and-the-declared-keys
  (let [m (make (start) [4 7 2])
        held (run m [:key :k/shift])]
    (is (some #{"KEYS"} (map #(get % 3) (r/draw held {:w 128 :h 64}))))
    (is (= (r/draw m {:w 128 :h 64}) (r/draw (run held [:key/up :k/shift]) {:w 128 :h 64})))
    (is (= [false false] (map :map [(run held [:app/resume]) (run held ck)])) "a lost key up cannot leave it open")
    (is (every? #(<= (count %) 21) r/key-map))
    (is (every? #(<= (count %) 20) (vals (:keys r/resistor))))
    (doseq [x [(start) m (run m up)]
            k [:k/c :k/del :k/mr :k/mplus :k/sqrt :k/open :k/close :k/mul :k/div :k/dot :k/spc :k/ans]]
      (is (= x (run x [:key k] [:key/up k])) "an unlisted key changes nothing (CADR-0114)"))))

(deftest stretches-to-160x120-and-200x120
  ;; SCR1-T3 (CADR-0197): every view fits each screen; the resistor sits in the middle with its
  ;; leads out to both edges, and the answer at the bottom right.
  (let [m (make (start) [4 7 2])
        flying (run (start) [:key :k/d4])
        views [(first (r/init {})) (start) flying m (run m up) (run m [:key :k/shift]) (make (start) [9 9 9 9])]]
    (doseq [scr (cons {:w 128 :h 64} fit/screens) x views]
      (is (= [] (fit/outside (r/draw x scr) scr)) (str (:w scr) "x" (:h scr))))
    (doseq [{:keys [w h] :as scr} fit/screens]
      (let [cmds (r/draw m scr)
            ox (quot (- w 128) 2) oy (quot (- h 64) 2)
            leads (filter #(= :fill (first %)) cmds)]
        (is (some #{[:group {:at [ox oy]}]} (map #(subvec % 0 2) (filter #(= :group (first %)) cmds))))
        (is (= [0 w] [(second (first leads)) (let [[_ x _ lw] (last leads)] (+ x lw))]) "leads reach both edges")
        (is (some #(and (= :text (first %)) (= (- h 11) (nth % 2)) (= {:align :right} (get % 4))) cmds)
            "the ohms on the bottom line")))))
