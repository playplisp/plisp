(ns plisp.rpn-test
  "Calc RPN: the X Y Z T stack, ENTER and stack lift, swap, roll, drop, LASTx, CLx, memory, the save,
  the screen and the demo."
  (:require [clojure.test :refer [deftest is testing]]
            [plisp.screen-fit :as fit]
            [plisp.rpn :as r]))

(def ^:private char-keys
  {\0 :k/d0 \1 :k/d1 \2 :k/d2 \3 :k/d3 \4 :k/d4 \5 :k/d5 \6 :k/d6 \7 :k/d7 \8 :k/d8 \9 :k/d9
   \. :k/dot \+ :k/add \- :k/sub \* :k/mul \/ :k/div \= :k/eq \( :k/open \) :k/close
   \D :k/del \R :k/mr \P :k/mplus \Q :k/sqrt \N :k/spc \A :k/ans})

(defn- events
  "Keys from a string: = is ENTER, ( swap, ) roll down, D DEL, R MR, P M+, Q root, N sign (SPC),
  A LASTx (ANS); ! means SHIFT then the next key."
  [s]
  (mapcat (fn [ch] (if (= ch \!) [[:key :k/shift] [:key/up :k/shift]] [[:key (char-keys ch)]])) s))

(defn- start [] (first (r/init {:now 0})))

(defn- run* [m evs]
  (reduce (fn [[m fx] ev] (let [[m2 fx2] (r/update-fn m ev {:now 0})] [m2 (into fx fx2)])) [m []] evs))

(defn- run [m & ss] (first (run* m (mapcat #(if (string? %) (events %) [%]) ss))))

(defn- x [s] (r/shown (run (start) s) :x))
(defn- stack [& ss] (let [m (apply run (start) ss)] (mapv #(r/shown m %) [:x :y :z :t])))

(deftest enter-and-the-four-operations
  (is (= "7" (x "3=4+")))
  (is (= "-1" (x "3=4-")))
  (is (= "12" (x "3=4*")))
  (is (= "0.75" (x "3=4/")))
  (is (= "33" (x "12=7=3*+")) "12 + 7 × 3, no brackets needed")
  (is (= "8" (x "2=3!*")) "SHIFT times is y to the x")
  (is (= "0.3" (x ".1=.2+")) "exact numbers"))

(deftest stack-lift
  (is (= "35" (x "3=4+5*")) "a number after an operation pushes the answer up")
  (is (= "9" (x "3==*")) "ENTER twice copies X")
  (is (= ["5" "3" "0" "0"] (stack "3=5")) "a number after ENTER writes over the copy"))

(deftest the-stack-moves
  (is (= ["1" "2" "0" "0"] (stack "1=2(")) "swap")
  (is (= "1" (x "1=2(-")) "2 - 1 after a swap")
  (is (= ["3" "2" "1" "4"] (stack "1=2=3=4)")) "roll down")
  (is (= ["1" "4" "3" "2"] (stack "1=2=3=4!)")) "SHIFT ) rolls up")
  (is (= ["1" "0" "0" "0"] (stack "1=2!=")) "SHIFT ENTER drops X")
  (is (= "10" (x "1=2=3=4+++")) "T copies itself down")
  (is (= ["1" "2" "3" "4"] (stack "4=3=2=1" [:wheel/turn -1 :left] [:wheel/turn 1 :left])) "the wheel rolls and back"))

(deftest lastx-clx-and-clear
  (is (= ["4" "7" "0" "0"] (stack "3=4+A")) "ANS is LASTx")
  (is (= "8" (x "3=4D5+")) "DEL on one digit clears X, and the next number writes over it")
  (is (= "12" (x "123D")) "DEL takes back a digit")
  (is (= ["0" "0" "0" "0"] (stack "1=2=3!D")) "SHIFT DEL clears the stack")
  (is (= "Error" (x "1=0/")))
  (is (= ["0" "1" "0" "0"] (stack "1=0/D")) "an error leaves the stack as it was"))

(deftest sign-percent-roots-memory
  (is (= "-5" (x "5N")))
  (is (= "-7" (x "3=4+N")))
  (is (= "-7" (x "3=4+!-")) "SHIFT minus is the sign too")
  (is (= ["30" "200" "0" "0"] (stack "200=15!/")) "percent of Y keeps Y")
  (is (= "230" (x "200=15!/+")))
  (is (= "3" (x "9Q")))
  (is (= "1.41421356237" (x "2Q")))
  (is (= "144" (x "12!Q")))
  (is (= "Error" (x "4NQ")))
  (let [m (run (start) "5P3P")]
    (is (= 8 (:mem m)))
    (is (= ["8" "3" "5" "0"] (mapv #(r/shown (run m "R") %) [:x :y :z :t])))
    (is (= 0 (:mem (run m "!R"))))
    (is (= 2 (:mem (run m "6!P"))))))

(deftest review-fixes
  (is (= "Error" (x "10=51!*=!/")) "a percent too big to show is an error")
  (is (= "1E50" (x ".1=50N!*")) "negative powers of small numbers keep their digits")
  (is (= "2.35898248759E31" (x ".3=60N!*")))
  (is (= "Error" (x "10=99!*9*PP")) "memory overflow is an error"))

(deftest the-save
  (let [[_ fx] (run* (start) (events "1=3/P2=5+"))
        put (last (filter #(= :store/put (first %)) fx))
        back (first (r/init {:now 0 :saved {(second put) (nth put 2)}}))]
    (is (= :rpn/s (second put)))
    (is (= (/ 1 3) (:mem back)))
    (is (= 7 (:x back)))
    (is (= 5 (:last back))))
  (is (= 0 (:x (first (r/init {:now 0 :saved {:rpn/s "junk"}}))))))

(deftest hold-shift-for-the-map
  (let [m (run (start) [:key :k/shift])
        m (first (r/update-fn m [:timer 500] {:now 500}))]
    (is (r/showing-map? m))
    (is (= "KEYS" (nth (nth (r/draw m {:w 128 :h 64}) 2) 3)))))

(deftest fits-every-screen
  (doseq [scr (conj fit/screens {:w 128 :h 64} {:w 400 :h 240})
          m [(start) (run (start) "12=7=3*+") (run (start) "1=3/=2Q=12345678901=99999999999*")
             (run (start) "1=0/") (run (start) "123456789012") (run (start) "5P")]]
    (testing (str (:w scr) "x" (:h scr))
      (is (= [] (fit/outside (r/draw m scr) scr)))
      (is (every? #(<= (count (str (nth % 3))) 64) (filter #(= :text (first %)) (r/draw m scr))))
      (is (= [] (fit/outside (r/draw (run m [:key :k/shift]) scr) scr))))))

(deftest the-demo-plays
  (let [seen (loop [m (start) now 0 i 0 seen #{}]
               (if (= i 600)
                 seen
                 (let [cx {:now now :rand 500}
                       k (r/demo m cx)
                       [m2 _] (cond (= k :click) (r/update-fn m [:wheel/click] cx)
                                    k (r/update-fn m [:key k] cx)
                                    :else [m []])
                       m2 (if (and (nil? k) (:sh m2)) (first (r/update-fn m2 [:key/up :k/shift] cx)) m2)]
                   (recur m2 (+ now 300) (inc i) (conj seen (r/shown m2 :x))))))]
    (is (contains? seen "33"))
    (is (contains? seen "1225"))
    (is (not (contains? seen "Error")))))
