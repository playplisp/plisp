(ns plisp.calc.session-test
  "APR2-T4 unit tests: `plisp.calc.session/step` and `subscriptions` (apps/calc/CONTRACT.md §6).

  The real editor is APR2-T3's (a later batch), so these tests swap `plisp.calc.editor/apply`
  for a small stand-in that follows CONTRACT.md §3.2 / §7 for the intents the session sends
  here: plain inserts, `[:op s]` (`s` + space), `[:spc]` (no space at 0 or after a space or `(`), `[:del]`, `[:c]` (cue on an empty
  text, else drop the last token), `[:ac]`, `[:undo]`, `[:cursor n]`, `[:jump]`,
  `[:set-text s]`, `[:recall s]`, `[:close]` (append `)` × depth; a trailing `/` is ignored
  with the cue and the hint `[:fraction-needs-denominator]`; a top-level `1 2` gets the hint
  `[:start-with-paren]`) and `[:touch]`. Eval answers are fed by hand."
  (:require [clojure.string :as str]
            [clojure.test :refer [deftest is testing use-fixtures]]
            [plisp.calc.editor :as editor]
            [plisp.calc.session :as session]))

;; --- the editor stand-in ---------------------------------------------------------------------

(defn- edit
  "calc-core `edited()`: rev + 1, hint and refusal cleared."
  [m]
  (-> m (update :editor/rev inc) (assoc :editor/hint nil :editor/refused? false)))

(defn- set-text [m s]
  (if (> (count s) 1024)
    (assoc m :editor/hint [:too-long])
    (-> m (assoc :editor/text s :editor/cursor (count s)) edit)))

(defn- ins [m s]
  (let [t (:editor/text m) c (:editor/cursor m)]
    (-> m
        (assoc :editor/text (str (subs t 0 c) s (subs t c)) :editor/cursor (+ c (count s)))
        edit)))

(defn- depth [t] (- (count (filter #{\(} t)) (count (filter #{\)} t))))

(defn- stand-in-apply [m [tag a]]
  (let [m (assoc m :editor/cue? false)
        t (:editor/text m)
        snap {:text t :cursor (:editor/cursor m)}]
    (case tag
      :insert (ins m a)
      :op     (ins m (str a " "))
      :spc    (let [c (:editor/cursor m)]
                (if (or (zero? c) (#{\space \(} (nth t (dec c))))
                  (edit m)
                  (ins m " ")))
      :del    (if (zero? (:editor/cursor m))
                m
                (-> m (assoc :editor/undo snap)
                    (assoc :editor/text (subs t 0 (dec (count t)))
                           :editor/cursor (dec (count t)))
                    edit))
      :c      (if (= "" t)
                (assoc m :editor/cue? true)
                (let [t' (str/replace t #"[^ ()]+ ?$" "")]
                  (-> m (assoc :editor/undo snap :editor/text t' :editor/cursor (count t'))
                      edit)))
      :ac     (-> m (cond-> (not= "" t) (assoc :editor/undo snap))
                  (assoc :editor/text "" :editor/cursor 0) edit)
      :undo   (if-let [{ut :text uc :cursor} (:editor/undo m)]
                (-> m (assoc :editor/text ut :editor/cursor uc :editor/undo nil) edit)
                m)
      :cursor (assoc m :editor/cursor (max 0 (min (count t) (+ (:editor/cursor m) a))))
      :jump   (assoc m :editor/cursor (if (= (:editor/cursor m) (count t)) 0 (count t)))
      :set-text (set-text m a)
      :recall (set-text (cond-> m (not= "" t) (assoc :editor/undo snap)) a)
      :close  (cond
                (str/blank? t) m
                (str/ends-with? t "/")
                (assoc m :editor/cue? true :editor/hint [:fraction-needs-denominator])
                :else
                (let [m (edit m)
                      t' (str t (apply str (repeat (max 0 (depth t)) ")")))
                      m (assoc m :editor/text t' :editor/cursor (count t'))]
                  (if (re-matches #"\d+ \d+" t')
                    (assoc m :editor/hint [:start-with-paren])
                    m)))
      :touch  (edit m)
      m)))

(use-fixtures :each (fn [f] (with-redefs [editor/apply stand-in-apply] (f))))

;; --- helpers ---------------------------------------------------------------------------------

(def blank (merge editor/initial session/initial {:harness/other :kept}))

(defn- run
  "Step `m` through `evs` (each an intent or event, or `[:at now ev]`); [model effects]."
  [m & evs]
  (reduce (fn [[m fx] ev]
            (let [[ev now] (if (= :at (first ev)) [(nth ev 2) (second ev)] [ev 0])
                  [m' fx'] (session/step m ev {:now now})]
              [m' (into fx fx')]))
          [m []]
          evs))

(defn- typed [m s] (first (apply run m (map (fn [c] [:insert (str c)]) s))))

(defn- answered
  "Type `s`, `=`, and answer with `printed` (ans and *1 bound as the service would)."
  [m s printed]
  (let [m (typed m s)
        [m [[_ id]]] (run m [:eval])]
    (first (run m [:eval/done id {:printed printed :vars {:ans printed}}]))))

(defn- view [m]
  (select-keys m [:editor/text :session/shown :session/continue? :session/history-pos]))

;; --- `=` -------------------------------------------------------------------------------------

(deftest equals-starts-an-evaluation
  (let [[m fx] (run (typed blank "(+ 1 2") [:eval])]
    (is (= [[:eval/start 1 "(+ 1 2)" {}]] fx))
    (is (= "(+ 1 2)" (:editor/text m)))
    (is (= {:id 1 :input "(+ 1 2)" :own-buffer? true :bind? true :started-at 0
            :cancelling? false}
           (:session/pending m)))
    (is (= 2 (:session/next-id m)))
    (is (= :kept (:harness/other m)) "other keys come back unchanged")))

(deftest equals-on-empty-or-blank-does-nothing
  (is (= [blank []] (run blank [:eval])))
  (let [m (typed blank " ")]
    (is (= [m []] (run m [:eval])))))

(deftest equals-stops-on-a-hint-and-puts-back-on-the-cue
  (testing "a hint after [:close]: no start"
    (let [[m fx] (run (typed blank "1 2") [:eval])]
      (is (= [] fx))
      (is (= [:start-with-paren] (:editor/hint m)))
      (is (nil? (:session/pending m)))))
  (testing "the cue (a dangling /) puts Continue back"
    (let [m (answered blank "1" "1")
          m (assoc m :editor/text "3/" :editor/cursor 2)
          [m fx] (run m [:eval])]
      (is (= [] fx))
      (is (true? (:session/continue? m))))))

(deftest a-success-pushes-binds-and-clears
  (let [m (typed blank "(+ 1 2")
        [m _] (run m [:eval])
        [m fx] (run m [:eval/done 1 {:printed "3" :vars {:ans "3"}}])]
    (is (= [] fx))
    (is (= [{:input "(+ 1 2)" :ok? true :text "3" :approx? false}] (:session/history m)))
    (is (= {:ans "3"} (:session/vars m)))
    (is (= {:editor/text "" :session/shown :result :session/continue? true
            :session/history-pos nil}
           (view m)))
    (is (nil? (:session/pending m)))
    (is (false? (:session/busy? m)))))

(deftest an-error-keeps-the-entry
  (let [m (typed blank "(ans")
        [m _] (run m [:eval])
        [m fx] (run m [:eval/error 1 {:message "Unable to resolve symbol: ans"}])]
    (is (= [] fx))
    (is (= [{:input "(ans)" :ok? false :text "Unable to resolve symbol: ans" :approx? false}]
           (:session/history m)))
    (is (= {} (:session/vars m)))
    (is (= {:editor/text "(ans)" :session/shown :error :session/continue? false
            :session/history-pos nil}
           (view m)))
    (testing "no Continue after an error: the operator is typed"
      (is (= "(ans)+ " (:editor/text (first (run m [:op "+"])))))
      (is (nil? (:session/shown (first (run m [:op "+"]))))))))

(deftest stale-answers-change-nothing
  (is (= [blank []] (run blank [:eval/done 9 {:printed "2" :vars {:ans "2"}}])))
  (is (= [blank []] (run blank [:eval/error 9 {:message "x"}])))
  (is (= [blank []] (run blank [:eval/cancelled 9])))
  (let [[m _] (run (typed blank "1") [:eval])]
    (is (= [m []] (run m [:eval/done 2 {:printed "2"}])))))

;; --- repeat `=` ------------------------------------------------------------------------------

(deftest repeat-equals-re-evaluates-the-last-input
  (let [m (answered blank "(* 2 3" "6")
        [m fx] (run m [:eval])]
    (is (= [[:eval/start 2 "(* 2 3)" {}]] fx))
    (is (= "(* 2 3)" (:editor/text m)))
    (is (nil? (:session/shown m)))
    (let [[m _] (run m [:eval/done 2 {:printed "6" :vars {:ans "6"}}])]
      (is (= 2 (count (:session/history m))) "each repeat is a history entry")
      (testing "AC disarms repeat"
        (let [[m fx] (run m [:ac] [:eval])]
          (is (= [] fx))
          (is (= "" (:editor/text m)))))
      (testing "C on the empty entry with a result acts as AC and disarms repeat"
        (let [[m fx] (run m [:c] [:eval])]
          (is (= [] fx))
          (is (nil? (:session/shown m))))))))

(deftest repeat-after-m+-is-the-inner-entry
  (let [m (typed blank "5")
        [m [[_ id]]] (run m [:m+])
        [m _] (run m [:eval/done id {:printed "5" :vars {:ans "5" :m-nonzero? true}}])
        [_ fx] (run m [:eval])]
    (is (= [[:eval/start 2 "5" {}]] fx))))

(deftest repeat-needs-a-history
  (let [m (assoc blank :session/continue? true)]
    (is (= [] (second (run m [:eval]))))))

;; --- Continue from answer, DEL, C ------------------------------------------------------------

(deftest continue-from-answer
  (let [m (answered blank "(+ 40 2" "42")
        [m fx] (run m [:op "+"])]
    (is (= [] fx))
    (is (= {:editor/text "(+ ans " :session/shown nil :session/continue? false
            :session/history-pos nil}
           (view m)))
    (is (true? (:session/just-continued? m)))
    (is (= :result (:session/pre-continue-shown m)))
    (is (= [[:eval/start 2 "(+ ans 5)" {}]] (second (run m [:insert "5"] [:eval]))))))

(deftest del-and-c-back-out-of-a-continue
  (let [m (first (run (answered blank "(+ 40 2" "42") [:op "*"]))]
    (doseq [k [[:del] [:c]]]
      (let [[m' fx] (run m k)]
        (is (= [] fx))
        (is (= {:editor/text "" :session/shown :result :session/continue? true
                :session/history-pos nil}
               (view m')) (str k))
        (is (= "(- ans " (:editor/text (first (run m' [:op "-"])))))))
    (testing "after any other key, DEL deletes one char"
      (let [[m' _] (run m [:insert "5"] [:del])]
        (is (= "(* ans " (:editor/text m')))))))

(deftest c-on-an-empty-entry
  (testing "with a result: as AC, no cue, Continue gone"
    (let [[m _] (run (answered blank "1" "1") [:c])]
      (is (= {:editor/text "" :session/shown nil :session/continue? false
              :session/history-pos nil}
             (view m)))
      (is (false? (:editor/cue? m)))
      (is (= "+ " (:editor/text (first (run m [:op "+"])))))))
  (testing "with nothing: the editor ignores it with the cue; replay-pos is put back"
    (let [m (assoc blank :session/replay-pos 3)
          [m _] (run m [:c])]
      (is (true? (:editor/cue? m)))
      (is (= 3 (:session/replay-pos m))))))

(deftest ac-clears-and-disarms
  (let [[m _] (run (answered blank "1" "1") [:ac])]
    (is (= {:editor/text "" :session/shown nil :session/continue? false
            :session/history-pos nil}
           (view m)))))

(deftest forwarded-intents-reach-the-editor
  (let [[m _] (run blank [:insert "1"] [:spc] [:insert "2"] [:del] [:undo])]
    (is (= "1 2" (:editor/text m)))))

;; --- busy ------------------------------------------------------------------------------------

(deftest busy-after-250-ms
  (let [m (typed blank "1")
        [m fx] (run m [:at 100 [:eval]])]
    (is (= [[:eval/start 1 "1" {}]] fx))
    (is (= {:timer 350} (session/subscriptions m)))
    (let [[m fx] (run m [:at 349 [:timer]])]
      (is (= [] fx))
      (is (false? (:session/busy? m)))
      (is (= {:timer 350} (session/subscriptions m)))
      (let [[m _] (run m [:at 350 [:timer]])]
        (is (true? (:session/busy? m)))
        (is (= {} (session/subscriptions m)))
        (is (= [m []] (run m [:at 400 [:timer]])) "a second timer changes nothing")
        (let [[m _] (run m [:at 900 [:eval/done 1 {:printed "1"}]])]
          (is (false? (:session/busy? m)))
          (is (= {} (session/subscriptions m)))))))
  (is (= {} (session/subscriptions blank)))
  (is (= [blank []] (run blank [:at 1000 [:timer]]))))

;; --- cancel ----------------------------------------------------------------------------------

(deftest c-cancels-the-evaluation
  (let [[m _] (run (typed blank "1") [:eval])
        [m fx] (run m [:c])]
    (is (= [[:eval/cancel 1]] fx))
    (is (true? (get-in m [:session/pending :cancelling?])))
    (is (= "1" (:editor/text m)) "the cancelling C is not a key")
    (is (= [] (:session/queue m)))
    (is (= [m []] (run m [:c])) "a second C does nothing")
    (is (= [m []] (run m [:ac])))
    (let [[m fx] (run m [:eval/cancelled 1])]
      (is (= [] fx))
      (is (= {:input "1" :ok? false :text "cancelled" :approx? false} (peek (:session/history m))))
      (is (= {:editor/text "1" :session/shown :error :session/continue? false
              :session/history-pos nil}
             (view m)))
      (is (= {} (session/subscriptions m)))
      (testing "then C works on the entry"
        (is (= "" (:editor/text (first (run m [:c]))))))))
  (testing "AC cancels too"
    (let [[m _] (run (typed blank "1") [:eval])]
      (is (= [[:eval/cancel 1]] (second (run m [:ac])))))))

;; --- the queue -------------------------------------------------------------------------------

(deftest input-waits-for-the-answer
  (let [[m _] (run (typed blank "1") [:eval])
        [m fx] (run m [:insert "5"] [:turn 1] [:next-view])]
    (is (= [] fx))
    (is (= "1" (:editor/text m)))
    (is (= [[:insert "5"] [:turn 1] [:next-view]] (:session/queue m)))
    (let [[m fx] (run m [:eval/done 1 {:printed "1" :vars {:ans "1"}}])]
      (is (= [] fx))
      (is (= [] (:session/queue m)))
      (is (= {:editor/text "5" :session/shown nil :session/continue? false
              :session/history-pos nil}
             (view m)))
      (is (= :decimal (:session/view-mode m))))))

(deftest queued-intents-see-the-answer
  (testing "a queued operator continues from the new answer"
    (let [[m _] (run (typed blank "(+ 1 2") [:eval] [:op "+"])
          [m _] (run m [:eval/done 1 {:printed "3" :vars {:ans "3"}}])]
      (is (= "(+ ans " (:editor/text m)))))
  (testing "a queued = starts the next evaluation; the rest wait for it"
    (let [[m _] (run (typed blank "1") [:eval] [:insert "2"] [:eval] [:insert "3"] [:spc])
          [m fx] (run m [:eval/done 1 {:printed "1"}])]
      (is (= [[:eval/start 2 "2" {}]] fx))
      (is (= [[:insert "3"] [:spc]] (:session/queue m)))
      (let [[m fx] (run m [:eval/done 2 {:printed "2"}])]
        (is (= [] fx))
        (is (= "3 " (:editor/text m)))
        (is (= [] (:session/queue m)))
        (is (= 2 (count (:session/history m)))))))
  (testing "the queue also runs after an error"
    (let [[m _] (run (typed blank "1") [:eval] [:insert "5"])
          [m _] (run m [:eval/error 1 {:message "x"}])]
      (is (= "15" (:editor/text m))))))

;; --- history ---------------------------------------------------------------------------------

(deftest history-holds-50-entries
  (let [m (reduce (fn [m i] (answered m (str i) (str i))) blank (range 1 56))
        h (:session/history m)]
    (is (= 50 (count h)))
    (is (vector? h))
    (is (= "6" (:input (first h))))
    (is (= "55" (:input (peek h))))))

(deftest the-history-cap-frees-the-dropped-entries
  ;; Review fix: a `subvec` would keep all 1000 entries alive behind a count of 50.
  (let [m (reduce (fn [m i]
                    (first (run (assoc m :editor/text "1" :editor/cursor 1)
                                [:eval]
                                [:eval/done (:session/next-id m) {:printed (str i)}])))
                  blank (range 1000))
        h (:session/history m)]
    (is (= 50 (count h)))
    (is (instance? clojure.lang.PersistentVector h))
    (is (not (instance? clojure.lang.APersistentVector$SubVector h)))
    (is (= "950" (:text (first h))))
    (is (= "999" (:text (peek h))))))

(deftest history-holds-8192-bytes-but-keeps-the-newest
  (let [big (apply str (repeat 1000 "é"))          ; 2000 bytes in UTF-8
        m (reduce (fn [m _]
                    (first (run (assoc m :editor/text "1" :editor/cursor 1)
                                [:eval]
                                [:eval/done (:session/next-id m) {:printed big}])))
                  blank (range 5))
        h (:session/history m)]
    (is (= 4 (count h)) "4 × 2001 = 8004 bytes fit, 5 do not")
    (let [huge (apply str (repeat 5000 "€"))       ; 15000 bytes
          [m _] (run (assoc m :editor/text "1" :editor/cursor 1)
                     [:eval] [:eval/done (:session/next-id m) {:printed huge}])]
      (is (= [{:input "1" :ok? true :text huge :approx? false}] (:session/history m))))))

;; --- vars, M+, M-, MC ------------------------------------------------------------------------

(deftest vars-come-from-the-service
  (let [m (answered blank "1" "1")
        [m _] (run m [:insert "2"] [:eval])
        [m fx] (run m [:eval/done 2 {:printed "2" :vars {:ans "2"}}])]
    (is (= {:ans "2"} (:session/vars m)))
    (is (not-any? #(= :eval/set-vars (first %)) fx))))

(deftest m+-wraps-and-evaluates
  (let [[m fx] (run (typed blank "(+ 2 3") [:m+])]
    (is (= [[:eval/start 1 "(m+ (+ 2 3))" {}]] fx))
    (is (= "(m+ (+ 2 3))" (:editor/text m)))
    (let [[m _] (run m [:eval/done 1 {:printed "5" :vars {:ans "5" :m-nonzero? true}}])
          [m fx] (run m [:m+])]
      (is (= [[:eval/start 2 "(m+ ans)" {}]] fx) "empty entry after a result: ans")
      (is (= "(m+ ans)" (:editor/text m)))))
  (testing "M- after an M+ error picks the head, never wraps twice"
    (let [[m _] (run (typed blank "x") [:m+])
          [m _] (run m [:eval/error 1 {:message "nope"}])
          [m fx] (run m [:m-])]
      (is (= "(m+ x)" (:input (peek (:session/history m)))))
      (is (= [[:eval/start 2 "(m- x)" {}]] fx))))
  (testing "M+ on an empty entry with nothing armed does nothing"
    (is (= [blank []] (run blank [:m+]))))
  (testing "too long once wrapped: hint, no start"
    (let [m (assoc blank :editor/text (apply str (repeat 1020 "1")) :editor/cursor 1020)
          [m fx] (run m [:m+])]
      (is (= [] fx))
      (is (= [:too-long] (:editor/hint m))))))

(deftest mc-keeps-the-entry-and-binds-nothing
  (let [m (answered blank "7" "7")
        m (typed m "1")
        [m fx] (run m [:mc])]
    (is (= [[:eval/start 2 "(mc)" {:bind? false}]] fx))
    (is (= "1" (:editor/text m)))
    (let [[m _] (run m [:eval/done 2 {:printed "0" :vars {:m-nonzero? false}}])]
      (is (= {:editor/text "1" :session/shown :result :session/continue? false
              :session/history-pos nil}
             (view m)))
      (is (= {:ans "7" :m-nonzero? false} (:session/vars m))))))

;; --- REPLAY ----------------------------------------------------------------------------------

(deftest replay-steps-to-older-entries
  (let [m (-> blank (answered "1" "1") (answered "2" "2"))]
    (is (= [blank []] (run blank [:replay])) "empty history: nothing")
    (let [[m1 _] (run m [:replay])
          [m2 _] (run m1 [:replay])
          [m3 _] (run m2 [:replay])]
      (is (= ["2" "1" "1"] (map :editor/text [m1 m2 m3])))
      (is (= [1 0 0] (map :session/replay-pos [m1 m2 m3])))
      (is (false? (:session/continue? m1)))
      (testing "any other key resets the walk"
        (is (= "2" (:editor/text (first (run m3 [:insert "0"] [:replay])))))
        (is (= {:text "10" :cursor 2} (:editor/undo (first (run m3 [:insert "0"] [:replay]))))
            "REPLAY over an entry saves it for UNDO")))))

;; --- the view and the wheel ------------------------------------------------------------------

(deftest next-view-cycles-and-keeps-continue
  (let [m (answered blank "1" "1/3")
        [m1 _] (run m [:next-view])
        [m3 _] (run m [:next-view] [:next-view] [:next-view])]
    (is (= :decimal (:session/view-mode m1)))
    (is (= :sci (:session/view-mode (first (run (answered blank "1" "1") [:next-view]))))
        "a view that looks the same is skipped (§14.9 #5)")
    (is (= :exact (:session/view-mode (first (run (answered blank "1" "abc") [:next-view]))))
        "no view looks different: it stays")
    (is (= :exact (:session/view-mode m3)))
    (is (true? (:session/continue? m3)))
    (is (= "(+ ans " (:editor/text (first (run m1 [:op "+"])))))))

(deftest the-wheel-moves-the-cursor-in-an-entry
  (let [m (typed blank "123")
        [m _] (run m [:turn 2])]
    (is (= 1 (:editor/cursor m)))
    (is (= 2 (:editor/cursor (first (run m [:turn -1])))))
    (is (= 3 (:editor/cursor (first (run m [:click])))))))

(deftest the-wheel-scrolls-a-long-result
  (let [long-text (apply str (repeat 30 "9"))
        m (answered blank "1" long-text)
        [m1 _] (run m [:turn -3])
        [m2 _] (run m1 [:turn -20])
        [m3 _] (run m2 [:turn 30])]
    (is (= 3 (:session/result-scroll m1)))
    (is (= 9 (:session/result-scroll m2)) "not past length - 21")
    (is (= 0 (:session/result-scroll m3)))
    (is (nil? (:session/history-pos m3)))
    (is (true? (:session/continue? m3)) "scrolling keeps Continue")))

(deftest history-browse-and-recall
  (let [m (-> blank (answered "1" "1") (answered "2" "2"))
        [m _] (run m [:turn 1])]
    (is (= {:editor/text "" :session/shown :result :session/continue? false
            :session/history-pos 0}
           (view m)))
    (let [[m _] (run m [:turn -1])]
      (is (nil? (:session/history-pos m)))
      (let [[m _] (run m [:ac] [:turn 1])]
        (is (= 1 (:session/history-pos m)) "no result shown: the newest is browsable")
        (let [[m _] (run m [:turn 1] [:turn 1])]
          (is (= 0 (:session/history-pos m)) "stops at the oldest")
          (is (= 1 (:session/history-pos (first (run m [:turn -1])))))
          (is (nil? (:session/history-pos (first (run m [:turn -2]))))))
        (let [[m _] (run m [:turn 2] [:click])]
          (is (= {:editor/text "1" :session/shown nil :session/continue? false
                  :session/history-pos nil}
                 (view m)))))))
  (testing "a click on a shown result recalls it"
    (let [[m _] (run (answered blank "(+ 1 1" "2") [:click])]
      (is (= "(+ 1 1)" (:editor/text m)))))
  (testing "an empty history: nothing"
    (is (= blank (first (run blank [:turn 1] [:turn -1] [:click]))))))

;; --- other events ----------------------------------------------------------------------------

(deftest other-events-are-ignored
  (let [m (answered blank "1" "1")]
    (doseq [ev [[:power/sleeping] [:app/resume] [:frame] [:something/else 1]]]
      (is (= [m []] (run m ev)) (str ev)))))

(deftest out-of-memory-sheds-the-history
  (let [entry (fn [i] {:input (str i) :ok? true :text (str i) :approx? false})
        after (fn [n message]
                (-> session/initial
                    (assoc :session/history (mapv entry (range n))
                           :session/pending {:id 1 :input "x" :own-buffer? true :bind? true})
                    (session/step [:eval/error 1 {:message message}] {:now 0})
                    first
                    :session/history))]
    (testing "the newest 10 stay, the error last"
      (let [h (after 12 "out of memory")]
        (is (= 10 (count h)))
        (is (= "3" (:input (first h))))
        (is (= {:input "x" :ok? false :text "out of memory" :approx? false} (peek h)))))
    (testing "fewer than 10 are kept"
      (is (= 5 (count (after 4 "out of memory"))))
      (is (= 10 (count (after 9 "out of memory")))))
    (testing "another error keeps all"
      (is (= 13 (count (after 12 "eval error: x")))))))
