(ns plisp.calc.clock-test
  "CLC1-T6: what changes with time (the cue, a long hint, Fish), saving and the view data. Driven
  through `plisp.calc.app/step`, the answers of the evaluator handed in."
  (:require [clojure.test :refer [deftest is testing]]
            [plisp.calc.app :as app]
            [plisp.calc.editor :as editor]
            [plisp.calc.save :as save]))

(defn- at [now] {:now now})
(defn- fresh ([] (fresh {})) ([saved] (first (app/init {:now 0 :saved saved}))))
(defn- go
  "Step events at `now`, effects of the last one: [model effects]."
  [m now & evs]
  (reduce (fn [[m _] ev] (app/step m ev (at now))) [m []] evs))
(defn- keys-of [m now & ks] (first (apply go m now (map (fn [k] [:key k]) ks))))
(defn- line2 [m] (second (app/screen m)))
(defn- timer [m] (:timer (app/subscriptions m)))

(def two-plus-two [:k/open :k/add :k/d2 :k/spc :k/d2 :k/eq])

(defn- answered
  "`m` after `ks` end in `=` at `now` and the evaluator says `printed`."
  [m now ks printed]
  (let [[m fx] (reduce (fn [[m _] k] (app/step m [:key k] (at now))) [m []] ks)
        id     (second (first fx))]
    (first (go m now [:eval/done id {:printed printed :approx? false :vars {:ans printed :m-nonzero? false}}]))))

(deftest fish-says-fish-then-loses-a-letter-then-says-four
  (let [m (answered (fresh) 50 two-plus-two "4")
        tick (fn [m now] (first (go m now [:timer])))]
    (is (= "Fish" (line2 m)))
    (is (= "4" (:text (peek (:session/history m)))) "the history holds 4")
    (is (= 1050 (timer m)))
    (is (= "Fish" (line2 (tick m 1049))))
    (is (= "Fis" (line2 (tick m 1050))))
    (is (= 1170 (timer (tick m 1050))))
    (is (= "Fi" (line2 (tick m 1170))))
    (is (= "F" (line2 (tick m 1290))))
    (is (= "" (line2 (tick m 1410))))
    (is (= "4" (line2 (tick m 1530))))
    (testing "any input, or leaving, ends it at once"
      (doseq [ev [[:key :k/shift] [:app/suspend] [:power/sleeping] [:app/resume]]]
        (is (= "4" (line2 (first (go m 60 ev)))) ev)))
    (testing "only exactly (+ 2 2), and only with a clock that runs"
      (is (= "4" (line2 (answered (fresh) 0 two-plus-two "4"))))
      (is (= "5" (line2 (answered (fresh) 50 [:k/open :k/add :k/d2 :k/spc :k/d3 :k/eq] "5")))))
    (testing "an error is not Fish"
      (let [[m fx] (reduce (fn [[m _] k] (app/step m [:key k] (at 50))) [(fresh) []] two-plus-two)]
        (is (= "no" (line2 (first (go m 50 [:eval/error (second (first fx)) {:message "no"}])))))))))

(deftest an-ignored-key-cues-for-300-ms
  (let [m (first (go (fresh) 100 [:key :k/c]))]
    (is (true? (:calc/cue? (app/view-data m))))
    (is (= 400 (timer m)))
    (testing "a later key that is not ignored gives no cue, although the editor does not see it"
      (doseq [ev [[:key :k/shift] [:wheel/turn 1 :left]]]
        (is (false? (:calc/cue? (app/view-data (first (go m 150 ev))))) ev)))
    (is (true? (:calc/cue? (app/view-data (first (go m 399 [:timer]))))))
    (is (false? (:calc/cue? (app/view-data (first (go m 400 [:timer]))))))
    (is (false? (:calc/cue? (app/view-data (first (go m 200 [:key :k/d1])))))
        "the next input ends it")))

(deftest a-long-hint-scrolls-by-itself
  ;; "fractions need whole numbers" is 28 wide, 7 more than line 2.
  (let [m (keys-of (fresh) 0 :k/d1 :k/dot :k/d5 :k/div)
        scroll (fn [m] (:session/result-scroll m))
        step (fn [[m now]] (let [t (timer m)] [(first (go m t [:timer])) t]))
        [m _] (step [m 0])                      ; the cue ends at 300, the first column too
        seven (nth (iterate step [m 300]) 6)]
    (is (= 1 (scroll m)))
    (is (= [7 2100] [(scroll (first seven)) (second seven)]))
    (is (= 3300 (timer (first seven))) "a longer stop at the end")
    (is (= 0 (scroll (first (step seven)))) "then from the start")))

(deftest it-saves-two-seconds-after-a-change-and-when-it-leaves
  (let [m (answered (fresh) 100 [:k/d7 :k/eq] "7")
        [m1 fx1] (go m 2100 [:timer])
        stored {:v 1 :history [["7" true "7" false]] :text "" :cursor 0 :view :exact :shown :result :continue? true}]
    (is (= 2100 (timer m)))
    (is (= [[:store/put :calc/save stored]] fx1))
    (is (nil? (timer m1)))
    (is (= [] (second (go m1 2200 [:app/suspend]))) "nothing changed since")
    (let [m2 (keys-of m1 2300 :k/d9)]
      (is (nil? (timer m2)) "typing alone does not start the save clock, as in Rust")
      (doseq [ev [[:app/suspend] [:power/sleeping]]]
        (is (= [[:store/put :calc/save (assoc stored :text "9" :cursor 1 :shown nil :continue? false)]]
               (second (go m2 2300 ev))))))
    (testing "what comes back"
      (let [m (fresh {:calc/save (assoc stored :text "(+ 1" :cursor 2 :view :sci :shown nil :continue? false)})]
        (is (= ["(+ 1" ""] (app/screen m)))
        (is (= 2 (:editor/cursor m)))
        (is (= :sci (:session/view-mode m)))
        (is (= [{:input "7" :ok? true :text "7" :approx? false}] (:session/history m)))
        (is (= [] (second (go m 10 [:app/suspend]))) "the store holds it already")))))

(deftest a-bad-save-restores-nothing
  (let [good {:v 1 :history [["1" true "1" false]] :text "" :cursor 0 :view :exact :shown :result :continue? true}]
    (is (= 1 (count (:session/history (save/migrate good)))))
    (doseq [bad [nil 1 "x" [] {} (dissoc good :v) (assoc good :v 2) (assoc good :history nil)
                 (assoc good :history '(1)) (assoc good :history [["1" true "1"]])
                 (assoc good :history [[1 true "1" false]]) (assoc good :text nil)
                 (assoc good :cursor 1) (assoc good :cursor -1) (assoc good :cursor nil)
                 (assoc good :shown :error) (assoc good :shown :x) (assoc good :history [])
                 (dissoc good :continue?) (assoc good :view :other) (assoc good :text (apply str (repeat 1025 "1")))]]
      (is (= {} (save/migrate bad)) (pr-str bad)))
    (testing "a history over the caps is cut as it is when it grows"
      (is (= 50 (count (:session/history (save/migrate (assoc good :history (vec (repeat 60 ["1" true "1" false]))))))))))
  (testing "the save of a full history fits its cap"
    (let [row ["\"" true (apply str (repeat 160 "\"")) false]
          m (merge (fresh) (save/migrate {:v 1 :history (vec (repeat 60 row)) :text (apply str (repeat 1024 "\""))
                                          :cursor 0 :view :decimal :shown nil :continue? false}))]
      (is (< (count (.getBytes (pr-str (save/->save m)) "UTF-8")) save/max-bytes))))
  (testing "one entry, longer than the history's cap: not saved, and no save is over the cap"
    (doseq [n [5999 6001 9000] c ["9" "\u4e2d" "\""]]
      (let [m (assoc (fresh) :session/history [{:input "x" :ok? true :text (apply str (repeat n c))}]
                     :editor/text (apply str (repeat 1024 "\u4e2d")))
            s (save/->save m)]
        (is (= (if (= n 5999) 1 0) (count (:history s))))
        (is (< (count (.getBytes (pr-str s) "UTF-8")) save/max-bytes)))))
  (testing "a row no entry can be is not a save"
    (is (= {} (save/migrate {:v 1 :history [["1" true (apply str (repeat 7000 "1")) false]]
                             :text "" :cursor 0 :view :exact :shown nil :continue? false})))))

(deftest a-return-looks-like-a-calculator-that-stayed
  (doseq [[ks printed line] [[[:k/d1 :k/div :k/d3 :k/eq] "1/3" "1/3"]]]
    (let [m (answered (fresh) 100 ks printed)
          m (first (go m 200 [:wheel/double-click :left]))
          [m fx] (go m 300 [:app/suspend])
          back (fresh {:calc/save (get-in fx [0 2])})]
      (is (= ["1/3" "0.333333333333\u2026"] (app/screen m) (app/screen back)))
      (is (= "(+ ans " (:editor/text (keys-of back 400 :k/add))) "and it continues from the answer")))
  (testing "an error shows with its entry"
    (let [m (assoc (fresh) :editor/text "x" :editor/cursor 1 :session/history [{:input "x" :ok? false :text "no" :approx? false}] :session/shown :error)]
      (is (= ["x" "no"] (app/screen (fresh {:calc/save (save/->save m)}))))))
  (testing "a result too long to save is not claimed to show"
    (let [m (assoc (fresh) :session/history [{:input "x" :ok? true :text (apply str (repeat 7000 "9")) :approx? false}]
                   :session/shown :result :session/continue? true)]
      (is (= {:shown nil :continue? false :history []} (select-keys (save/->save m) [:shown :continue? :history]))))))

(deftest a-refused-save-is-asked-for-again
  (let [m (answered (fresh) 100 [:k/d7 :k/eq] "7")
        [m _] (go m 2100 [:timer])
        [m _] (go m 2101 [:store/refused [:calc/save] :full])]
    (is (= :store/put (ffirst (second (go m 2200 [:app/suspend])))))))

(deftest a-wheel-turn-does-not-restart-a-scrolling-hint
  (let [m (keys-of (fresh) 0 :k/d1 :k/dot :k/d5 :k/div)
        m (first (go m 300 [:timer]))
        m (first (go m 310 [:wheel/turn 1 :left]))]
    (is (= 1 (:session/result-scroll m)))))

(deftest serial-text-is-typed-as-it-comes
  (let [m (first (go (fresh) 0 [:input/text "(+ 1.5.5 x)\n\t"]))]
    (is (= "(+ 1.5.5 x)" (:editor/text m)) "no key rules, no control characters")
    (is (= 11 (:editor/cursor m))))
  (let [m (first (go (fresh) 0 [:input/text (str "" (apply str (repeat 4000 "1")))]))]
    (is (= 1024 (count (:editor/text m))) "what fits")
    (is (= [:too-long] (:editor/hint m)))
    (is (= 1024 (count (:editor/text (first (go m 1 [:input/text "2"])))))))
  (testing "nothing but control characters changes nothing"
    (is (= 0 (:editor/rev (first (go (fresh) 0 [:input/text "
"])))))))

(deftest shift-0-only-uses-up-the-latch
  (let [m (answered (fresh) 100 [:k/d7 :k/eq] "7")
        m (keys-of m 200 :k/shift :k/d0)]
    (is (= ["7" "7" false] (conj (app/screen m) (:keys/shift? m))))
    (is (= "(+ ans " (:editor/text (keys-of m 300 :k/add))) "Continue is kept")
    (is (= "1" (:editor/text (keys-of (fresh) 0 :k/d1 :k/shift :k/d0))))))

(deftest the-view-follows-the-entry
  (let [m (keys-of (fresh) 0 :k/open :k/open :k/close)
        v (fn [m] (select-keys (app/view m nil) [:calc/depth :calc/match :calc/hint]))]
    (is (= {:calc/depth 1 :calc/match 1 :calc/hint nil} (v m)))
    (is (= {:calc/depth 1 :calc/match nil :calc/hint nil} (v (first (go m 1 [:wheel/turn 3 :left])))))
    (is (= {:calc/depth -1 :calc/match 0 :calc/hint [:extra-close 4]}
           (v (first (go m 1 [:key :k/close] [:key :k/close] [:wheel/turn 1 :left])))))))

(deftest the-paren-that-matches-the-cursor
  (let [m (fn [text cursor] (editor/match-pos {:editor/text text :editor/cursor cursor}))]
    (is (= 6 (m "(+ 1 2)" 0)))
    (is (= 0 (m "(+ 1 2)" 7)) "just before the cursor")
    (is (= 0 (m "(+ 1 2)" 6)))
    (is (nil? (m "(+ 1 2" 0)))
    (is (nil? (m ")(" 1)))
    (is (nil? (m "(\")\"" 2)) "not in a string")
    (is (= 0 (m "(())" 4)) "at the end: the one just before")))

(deftest the-view-data
  (let [m (answered (fresh) 100 [:k/d7 :k/eq] "1/3")
        v (app/view-data m)]
    (is (= {:calc/buffer "" :calc/cursor 0 :calc/depth 0 :calc/shown :result :calc/view-mode :exact
            :calc/ans "1/3" :calc/memory-nonzero? false :calc/result-text "1/3" :calc/shift? false
            :calc/approx? false :calc/cue? false :calc/history-pos nil :calc/hint nil}
           (select-keys v [:calc/buffer :calc/cursor :calc/depth :calc/shown :calc/view-mode :calc/ans
                           :calc/memory-nonzero? :calc/result-text :calc/shift? :calc/approx? :calc/cue?
                           :calc/history-pos :calc/hint]))))
  (testing "what the evaluator knows shows before the first evaluation"
    (let [m (first (app/init {:now 0 :saved {} :eval {:ans "9" :m-nonzero? true}}))]
      (is (= ["9" true] ((juxt :calc/ans :calc/memory-nonzero?) (app/view m nil))))))
  (testing "after a return: what another app evaluated in between"
    (let [m (first (app/step (fresh) [:app/resume] {:now 9 :eval {:ans "8" :m-nonzero? false}}))]
      (is (= ["8" false] ((juxt :calc/ans :calc/memory-nonzero?) (app/view m nil))))))
  (testing "a number the evaluator refused to keep is not continued from"
    (let [m (answered (fresh) 100 [:k/d7 :k/eq] "7")
          [m fx] (reduce (fn [[m _] k] (app/step m [:key k] (at 200))) [m []] [:k/d8 :k/eq])
          m (first (go m 200 [:eval/done (second (first fx)) {:printed "88" :approx? false :vars {:ans "7" :m-nonzero? false}}]))]
      (is (= "+ " (:editor/text (keys-of m 300 :k/add))))))
  (testing "the same view is the same map"
    (let [m (fresh)]
      (is (identical? (app/view m nil) (app/view (first (go m 5 [:timer])) nil))))))
