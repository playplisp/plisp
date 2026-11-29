(ns plisp.classic-test
  "Calc Classic: infix entry, precedence, the running total, repeat =, CE and AC, memory, %, sign,
  the tape, the save, the screen and the demo."
  (:require [clojure.test :refer [deftest is testing]]
            [plisp.screen-fit :as fit]
            [plisp.classic :as c]))

(def ^:private char-keys
  {\0 :k/d0 \1 :k/d1 \2 :k/d2 \3 :k/d3 \4 :k/d4 \5 :k/d5 \6 :k/d6 \7 :k/d7 \8 :k/d8 \9 :k/d9
   \. :k/dot \+ :k/add \- :k/sub \* :k/mul \/ :k/div \= :k/eq \( :k/open \) :k/close
   \D :k/del \R :k/mr \P :k/mplus \Q :k/sqrt \N :k/spc \A :k/ans})

(defn- events
  "Keys from a string: digits and + - * / = ( ) . as on the pad; D DEL, R MR, P M+, Q root,
  N SPC (sign), A ANS; ! means SHIFT then the next key."
  [s]
  (loop [cs (seq s) out []]
    (if (empty? cs)
      out
      (let [ch (first cs)]
        (if (= ch \!)
          (recur (rest cs) (conj out [:key :k/shift] [:key/up :k/shift]))
          (recur (rest cs) (conj out [:key (char-keys ch)])))))))

(defn- start [] (first (c/init {:now 0})))

(defn- run* [m evs]
  (reduce (fn [[m fx] ev] (let [[m2 fx2] (c/update-fn m ev {:now 0})] [m2 (into fx fx2)])) [m []] evs))

(defn- run [m & ss] (first (run* m (mapcat #(if (string? %) (events %) [%]) ss))))

(defn- shows [s] (second (c/lines (run (start) s))))

(deftest numbers-as-text
  (is (= "0" (c/fmt 0)))
  (is (= "42" (c/fmt 42)))
  (is (= "-2.5" (c/fmt (/ -5 2))))
  (is (= "0.333333333333" (c/fmt (/ 1 3))))
  (is (= "0.666666666667" (c/fmt (/ 2 3))))
  (is (= "123456789012" (c/fmt 123456789012)))
  (is (= "1.23456789012E12" (c/fmt 1234567890123)))
  (is (= "1E-7" (c/fmt (/ 1 10000000))))
  (is (= "0.00012" (c/fmt (/ 12 100000)))))

(deftest infix-with-precedence
  (is (= "5" (shows "2+3=")))
  (is (= "14" (shows "2+3*4=")))
  (is (= "20" (shows "(2+3)*4=")))
  (is (= "0.3" (shows ".1+.2=")) "exact: no binary rounding")
  (is (= "1024" (shows "2!*10=")) "SHIFT times is x to the y")
  (is (= "-1" (shows "2-3=")))
  (is (= "2.5" (shows "5/2="))))

(deftest the-running-total
  (is (= "3" (shows "2+3*")) "times waits for its right side")
  (is (= "14" (shows "2+3*4+")) "plus finishes what came before")
  (is (= "5" (shows "(2+3)")))
  (is (= ["2+3×" "3"] (c/lines (run (start) "2+3*"))))
  (is (= "2+3×" (first (c/lines (run (start) "2+3-*")))) "a new operator replaces the last one"))

(deftest equals-again-repeats
  (is (= "8" (shows "2+3==")))
  (is (= "11" (shows "2+3===")))
  (is (= "99" (shows "12+7*3==")))
  (is (= "8" (shows "2+3=+3=")) "an operator after = goes on from the answer")
  (is (= "7" (shows "2+3=7")) "a digit after = starts again")
  (is (= "4" (shows "2+=")) "a missing right side is the shown number"))

(deftest clear-entry-and-all-clear
  (is (= "12" (shows "123D")))
  (is (= "0" (shows "5D")))
  (is (= "9" (shows "2+5DD7=")) "DEL on a lone 0 drops the number")
  (is (= "7" (shows "2+5DDD7=")) "then DEL takes back the operator")
  (is (= "9" (shows "2+5D7=")))
  (is (= ["" "0"] (c/lines (run (start) "2+3*4!D"))) "SHIFT DEL clears everything")
  (is (= "Error" (shows "1/0=")))
  (is (= "4" (shows "1/0=4")) "a digit after an error starts again")
  (is (= "0" (shows "1/0=D"))))

(deftest sign-percent-and-roots
  (is (= "-5" (shows "5N")))
  (is (= "-3" (shows "5N+2=")))
  (is (= "-2" (shows "2!-")) "SHIFT minus is the sign too")
  (is (= "115" (shows "100+15!/=")) "plus a percent of the number before it")
  (is (= "30" (shows "200*15!/=")) "times a percent")
  (is (= "0.5" (shows "50!/")))
  (is (= "200+15%=" (first (c/lines (run (start) "200+15!/=")))) "the tape keeps the percent as typed")
  (is (= "210" (shows "200+15!/D10=")) "DEL drops a percent like a number")
  (is (= "3" (shows "9Q")))
  (is (= "1.41421356237" (shows "2Q")))
  (is (= "144" (shows "12!Q")) "SHIFT root squares")
  (is (= "Error" (shows "4NQ")) "no root of a negative"))

(deftest memory-and-answer
  (let [m (run (start) "5P3P")]
    (is (= 8 (:mem m)))
    (is (= "8" (second (c/lines (run m "R")))))
    (is (= "M" (c/status m)))
    (is (= 0 (:mem (run m "!R"))) "SHIFT MR clears the memory")
    (is (= 2 (:mem (run m "6!P"))) "SHIFT M+ takes away"))
  (is (= "15" (shows "2+3=A*3=")) "ANS is the last answer")
  (is (= "13" (shows "10P2+R+1=")) "MR is a number like a typed one"))

(deftest review-fixes
  (is (= "8" (shows "5-N3=")) "sign before the digits")
  (is (= "-10" (shows "5*N2=")))
  (is (= "-3" (shows "N3=")) "sign first, then the digits")
  (is (= "10000" (shows "9999.99999999+.000000009=")) "a carry is not a power of ten")
  (is (= "1.73205080757" (shows "(1+2)Q")) "root of a closed group")
  (is (= "18" (shows "2*(1+2)!Q=")) "2 times the square of a group")
  (is (= "8" (shows "4!*1.5=")) "a half power")
  (is (= "1E-31" (shows ".1!*31=")) "small results survive")
  (let [long (apply str (interpose "+" (repeat 30 "123456789")))
        m (run (start) (apply str (repeat 12 (str long "="))))]
    (is (every? #(<= (count (:e %)) 40) (:tape m)))
    (is (< (count (pr-str (nth (#'c/save m) 2))) 4096) "the save fits its store")
    (is (every? #(<= (count (str (nth % 3))) 64) (filter #(= :text (first %)) (c/draw m {:w 400 :h 240}))))))

(deftest digits-are-capped
  (is (= "123456789012" (shows "1234567890123")) "12 digits at most")
  (is (= "1.5" (shows "1..5")) "one dot"))

(deftest the-tape
  (let [m (run (start) "2+3=" "4*5=" "9-1=")]
    (is (= [["2+3" "5"] ["4×5" "20"] ["9-1" "8"]] (mapv (juxt :e :r) (:tape m))))
    (let [b (run m [:wheel/turn -1 :left])]
      (is (= ["4×5=" "20"] (c/lines b)) "turn back to an older line")
      (is (= "20" (second (c/lines (run b [:wheel/click])))) "click takes its answer")
      (is (= "21" (second (c/lines (run b [:wheel/click] "+1=")))))
      (is (nil? (:pos (run b [:wheel/turn 5 :left]))) "turning past the newest leaves the tape"))
    (is (not-any? #(= "9-1" (nth % 3)) (filter #(= :text (first %)) (c/draw m {:w 200 :h 120})))
        "the answer on show is not also a tape row")))

(deftest the-save
  (let [[m fx] (run* (start) (events "1/3=P2+3="))
        put (last (filter #(= :store/put (first %)) fx))
        back (first (c/init {:now 0 :saved {(second put) (nth put 2)}}))]
    (is (= :classic/s (second put)))
    (is (= (/ 1 3) (:mem back)))
    (is (= (:tape m) (:tape back)))
    (is (= 5 (:res back))))
  (is (= [] (:tape (first (c/init {:now 0 :saved {:classic/s "junk"}}))))))

(deftest hold-shift-for-the-map
  (let [m (run (start) [:key :k/shift])
        m (first (c/update-fn m [:timer 500] {:now 500}))]
    (is (c/showing-map? m))
    (is (= "KEYS" (nth (nth (c/draw m {:w 128 :h 64}) 2) 3)))))

(deftest fits-every-screen
  (doseq [scr (conj fit/screens {:w 128 :h 64})
          m [(start) (run (start) "2+3*4=" "1/3=" "12345678901*99999999999=" "2+3*(4")
             (run (start) "1/0=") (run (start) "2+3=" "5*5=" [:wheel/turn -1 :left])
             (run (start) "12345678901*99999+12345678901*99999+12345678901*99999+123")]]
    (testing (str (:w scr) "x" (:h scr))
      (is (= [] (fit/outside (c/draw m scr) scr)))
      (is (= [] (fit/outside (c/draw (run m [:key :k/shift]) scr) scr))))))

(deftest the-demo-plays
  (let [ms (loop [m (start) now 0 i 0 seen #{}]
             (if (= i 600)
               seen
               (let [cx {:now now :rand 500}
                     k (c/demo m cx)
                     [m2 _] (cond (= k :click) (c/update-fn m [:wheel/click] cx)
                                  k (c/update-fn m [:key k] cx)
                                  :else [m []])
                     m2 (if (and (nil? k) (:sh m2)) (first (c/update-fn m2 [:key/up :k/shift] cx)) m2)]
                 (recur m2 (+ now 300) (inc i) (conj seen (second (c/lines m2)))))))]
    (is (contains? ms "99"))
    (is (contains? ms "1024"))
    (is (not (contains? ms "Error")))))
