(ns plisp.bits-test
  "Bits: the evaluator, words, flags, keys in each base, the bit walk and the demo."
  (:require [clojure.test :refer [deftest is]]
            [plisp.bits :as b]
            [plisp.screen-fit :as fit]))

(def m16 {:base :hex :word 16 :signed false})
(defn- start [] (assoc (first (b/init {:now 0})) :hold false))
(defn- run [m & evs] (reduce (fn [m e] (first (b/update-fn m e {:now 0}))) m evs))
(defn- keys* [m & ks] (apply run m (map (fn [k] [:key k]) ks)))

(deftest numbers
  (is (= "D0A0" (b/to-text 53408 16)))
  (is (= 57005 (b/from-text "DEAD" 16)))
  (is (nil? (b/from-text "12" 2)))
  (is (= -1 (b/signed-value 65535 16))))

(deftest the-evaluator
  (is (= [53408 #{}] (b/run-line "(and DEAD F0F0)" m16)))
  (is (= [53408 #{}] (b/run-line "(and DEAD F0F0" m16)) "a missing ) is added")
  (is (= [0 #{:c}] (b/run-line "(+ FFFF 1)" m16)) "past the top: C; -1 + 1 is no signed overflow")
  (is (= [65535 #{:c}] (b/run-line "(- 0 1)" m16)))
  (is (= [32768 #{:v}] (b/run-line "(+ 7FFF 1)" m16)))
  (is (= [255 #{}] (b/run-line "(not FF00)" m16)))
  (is (= [65280 #{}] (b/run-line "(shl FF 8)" m16)))
  (is (= [15 #{}] (b/run-line "(shr F0 4)" m16)))
  (is (= [6 #{}] (b/run-line "(xor 5 3)" m16)))
  (is (= [1 #{}] (b/run-line "(rem 10 3)" m16)))
  (is (= "divide by 0" (b/run-line "(/ 1 0)" m16)))
  (is (= "what is G?" (b/run-line "G" m16)))
  (is (= [300 #{}] (b/run-line "(+ 200 100)" (assoc m16 :base :dec))))
  (is (= [44 #{:c}] (b/run-line "(+ 200 100)" (assoc m16 :base :dec :word 8))))
  (is (= [65534 #{}] (b/run-line "(* -1 2)" (assoc m16 :base :dec :signed true))) "signed: -2")
  (is (= [88 #{}] (b/run-line "(shl 1011 11)" (assoc m16 :base :bin)))))

(deftest keys-in-hex
  (let [m (keys* (run (start) [:key :k/shift] [:key/up :k/shift]) :k/d1 :k/div :k/add :k/open :k/div :k/spc :k/sub :k/d0 :k/sub :k/d0)]
    (is (= "(and DEAD F0F0" (:in m)))
    (is (= 53408 (:ans (keys* m :k/eq))))
    (is (= "(+ " (:in (keys* (run (start) [:key :k/shift] [:key/up :k/shift]) :k/add))) "SHIFT gives the operator back")))

(deftest keys-in-dec-and-bin
  (let [d (run (start) [:key :k/shift] [:key/up :k/shift] [:key :k/eq])]
    (is (= :dec (:base d)))
    (is (= "(+ 1" (:in (keys* d :k/add :k/d1))))
    (is (= "1" (:in (keys* (run d [:key :k/shift] [:key/up :k/shift] [:key :k/eq]) :k/d1 :k/d2))) "binary takes 0 and 1 only")))

(deftest words-and-sign
  (let [m (keys* (start) :k/d1 :k/d2 :k/d3 :k/d4 :k/eq)]
    (is (= 52 (:ans (keys* m :k/dot :k/dot :k/dot))) "32 then 8: 0x1234 keeps 0x34")
    (is (:signed (keys* m :k/shift :k/d6)))))

(deftest the-bits
  (let [m (keys* (start) :k/d8 :k/eq)]
    (is (= 1 (:cur (run m [:wheel/turn 2 :left]))))
    (is (= 10 (:ans (run m [:wheel/turn 2 :left] [:wheel/click]))) "bit 1 flipped")
    (is (= 16 (:ans (run m [:key :k/shift] [:key/up :k/shift] [:wheel/turn 1 :left]))) "SHIFT slides the word")
    (is (= #{:c} (:flags (run (keys* (start) :k/d8 :k/d0 :k/d0 :k/d0 :k/eq) [:key :k/shift] [:wheel/turn 1 :left]))))
    (is (some (fn [c] (= :invert (first c))) (b/draw (run m [:wheel/turn 1 :left]) {:w 128 :h 64})))))

(deftest hold-shift-for-the-map
  (let [m (run (start) [:key :k/shift])]
    (is (= {:timer 400} (b/subscriptions m)))
    (is (b/showing-map? (first (b/update-fn m [:timer] {:now 500}))))))

(deftest the-demo-goes-through-each-base
  (let [seen (loop [m (first (b/init {:now 0})) now 0 i 0 seen #{}]
               (if (= i 200) seen
                   (let [cx {:now now :rand 0 :late m}
                         p (b/demo m cx)
                         e (cond (= p :click) [:wheel/click] p [:key p] :else [:timer])
                         ;; the host lets go of a held key when the player returns another
                         m2 (first (b/update-fn m e cx))
                         m2 (if (and (= p :k/shift)) (first (b/update-fn m2 [:key/up :k/shift] cx)) m2)]
                     (recur m2 (+ now 300) (inc i) (conj seen [(:base m2) (:ans m2)])))))]
    (is (contains? seen [:hex 53408]))
    (is (contains? seen [:dec 300]))
    (is (contains? seen [:bin 88]))))

(deftest review-findings
  (let [m32 (assoc m16 :word 32)]
    (is (= [1 #{:c}] (b/run-line "(* FFFFFFFF FFFFFFFF)" m32)) "a 32-bit product never overflows a long")
    (is (= [1 #{}] (b/run-line "(* FFFFFFFF FFFFFFFF)" (assoc m32 :signed true))) "-1 * -1 = 1: no C in signed mode, no V")
    (is (= [65535 #{}] (b/run-line "(/ FFFF 1)" m16)) "unsigned / never lights V")
    (is (= [32768 #{}] (b/run-line "(rem 8000 9000)" m16)))
    (is (= [0 #{:c}] (b/run-line "(shl 80000000 20)" m32)) "a 1 shifted off a 32-bit word lights C")
    (is (= [0 #{:c}] (b/run-line "(shl 80000000 1)" m32)))
    (is (= {:ans 0 :flags #{:c}} (select-keys (run (keys* (assoc (start) :word 32) :k/d1 :k/eq) [:key :k/shift] [:wheel/turn 32 :left]) [:ans :flags])))))

(deftest a-chord-uses-up-shift
  (let [m (run (start) [:key :k/shift] [:key :k/d1] [:key/up :k/shift] [:key :k/d2])]
    (is (= "(and 2" (:in m)))))

(deftest keys-bits-does-not-use-change-nothing
  (let [m (run (start) [:key :k/d1])]
    (doseq [k [:k/mr :k/mplus]]
      (is (= m (run m [:key k] [:key/up k])) k)
      (is (= "12" (:in (run m [:key :k/shift] [:key k] [:key/up :k/shift] [:key :k/d2]))) "a chord with one uses up SHIFT"))))

(deftest stretches-to-160x120-and-200x120
  ;; SCR1-T3 (CADR-0197): every view fits each screen, 128 x 64 too (the bit rows were 6 px a
  ;; character too wide for the 5 px sums before); the cursor sits on its bit.
  (let [m (keys* (start) :k/d8 :k/eq)
        words (for [w [8 16 32] cur [nil 0 (dec w)]] (assoc m :word w :cur cur))
        typed (apply keys* (start) (repeat 40 :k/d1))
        mapm (first (b/update-fn (run (start) [:key :k/shift]) [:timer] {:now 400}))]
    (doseq [scr (cons {:w 128 :h 64} fit/screens)
            m (concat [(start) typed mapm (assoc m :err "too big")
                       (assoc m :err (apply str (repeat 60 "x"))) (assoc m :base :bin :word 32 :ans 4294967295)]
                      words)]
      (is (= [] (fit/outside (b/draw m scr) scr)) (str (:w scr) "x" (:h scr) " word " (:word m) " cur " (:cur m))))
    (doseq [{:keys [w] :as scr} fit/screens]
      (let [cmds (b/draw (assoc m :cur 0) scr)
            [_ x0 _ text] (last (filter #(and (= :text (first %)) (re-find #"^[01 ]+$" (nth % 3))) cmds))
            [_ ix] (first (filter #(= :invert (first %)) cmds))]
        (is (= (dec w) (+ x0 (* 6 (count text)) -2)) "the bits end at the right edge")
        (is (= (+ x0 (* 6 (dec (count text)))) (inc ix)) "bit 0's cursor is on the last character")))))
