(ns plisp.runner.eval-test
  "APR2-T0 red tests for APR2-T5: the `:eval` double (apps/runner/CONTRACT.md §8). The oracle's
  behaviour is tools/oracle.bb's (one line per form, `!! <message>` on an error, the prelude's
  `m` atom loaded first)."
  (:require [clojure.test :refer [deftest is]]
            [plisp.runner.core :as core]
            [plisp.runner.eval :as ev]))

(deftest a-new-double-has-no-vars
  (is (= {:vars {}} (ev/new-double))))

(deftest definitions-in-var-order
  (is (= ["(def ans 3)" "(def *1 3)" "(def *2 1/2)" "(reset! m 5)"]
         (ev/definitions '{m "5" *2 "1/2" *1 "3" ans "3"}))))

(deftest definitions-drop-the-bigint-n
  ;; tools/oracle.bb rejects N-suffixed integers (check-token!); the value is the same without it.
  (is (= ["(def ans 9223372036854775808)"] (ev/definitions '{ans "9223372036854775808N"}))))

(deftest oracle-args-end-with-the-source-and-the-memory
  (is (= ["(+ 1 2)" "@m"] (ev/oracle-args {} "(+ 1 2)")))
  (is (= ["(def ans 3)" "(+ ans 1)" "@m"] (ev/oracle-args '{ans "3"} "(+ ans 1)"))))

(deftest a-success-binds-ans-and-shifts-the-stars
  (let [state '{:vars {ans "3" *1 "3" *2 "2" *3 "1" m "0"}}
        lines ["#'user/ans" "#'user/*1" "#'user/*2" "#'user/*3" "0" "4" "0"]
        [st e] (ev/answer state [:eval/start 7 "(+ ans 1)" {}] lines)
        vars '{ans "4" *1 "4" *2 "3" *3 "2" m "0"}]
    (is (= {:vars vars} st))
    (is (= [:eval/done 7 {:printed "4" :approx? false :vars {:ans "4" :m-nonzero? false}}] e))))

(deftest an-error-keeps-ans-and-reads-the-memory
  (let [[st e] (ev/answer '{:vars {ans "3"}} [:eval/start 2 "(foo)" {}]
                          ["#'user/ans" "!! Unable to resolve symbol: foo" "0"])]
    (is (= [:eval/error 2 {:message "Unable to resolve symbol: foo"}] e))
    (is (= '{:vars {ans "3" m "0"}} st))))

(deftest bind-false-changes-only-the-memory
  ;; MC (CONTRACTS.md §12.8 #10): never binds ans or *1..*3.
  (let [[st e] (ev/answer '{:vars {ans "3" *1 "3" m "5"}} [:eval/start 3 "(mc)" {:bind? false}]
                          ["#'user/ans" "#'user/*1" "5" "0" "0"])]
    (is (= '[:eval/done 3 {:printed "0" :approx? false :vars {:ans "3" :m-nonzero? false}}] e))
    (is (= '{:vars {ans "3" *1 "3" m "0"}} st))))

(deftest set-vars-is-recorded-and-cancel-gives-nothing
  (is (= '[{:vars {ans "2" m "5"}} []]
         (ev/handle {:vars {}} '[:eval/set-vars {ans "2" x "9" m 5}])))
  (is (= [{:vars {}} []] (ev/handle {:vars {}} [:eval/cancel 1])))
  (is (= [{:vars {}} []] (ev/handle {:vars {}} [:log "x"]))))

(deftest the-oracle-answers-and-remembers-the-memory
  ;; Runs bb tools/oracle.bb (a subprocess) from the repo root.
  (let [[s1 [e1]] (ev/handle (ev/new-double) [:eval/start 1 "(+ 1 2)" {}])
        _ (is (= '[:eval/done 1 {:printed "3" :approx? false :vars {:ans "3" :m-nonzero? false}}] e1))
        [s2 [e2]] (ev/handle s1 [:eval/start 2 "(m+ (* ans 2))" {}])
        _ (is (= '[:eval/done 2 {:printed "6" :approx? false :vars {:ans "6" :m-nonzero? true}}] e2))
        [_ [e3]] (ev/handle s2 [:eval/start 3 "(+ @m *2)" {}])]
    (is (= "9" (:printed (nth e3 2))))))

(deftest a-transcript-with-eval-oracle-gets-the-answer-as-the-next-event
  ;; CONTRACT.md §8.6-§8.8. The APR1 runner ignores :eval and :expect-eval; APR2-T5 adds them.
  (is (map? (ev/new-double)) "not implemented: APR2-T5")
  (let [app {:uses #{:eval}
             :init (fn [_] [{:last nil} []])
             :update (fn [m ev _]
                       (case (first ev)
                         :go [m [[:eval/start 1 "(+ 1 2)" {}]]]
                         :eval/done [(assoc m :last (:printed (nth ev 2))) []]
                         [m []]))}
        t   {:app app :paths [] :eval :oracle
             :steps [{:init {}}
                     {:event [:go]
                      :expect {:model {:last nil} :effects [[:eval/start 1 "(+ 1 2)" {}]]}
                      :expect-eval {:events '[[:eval/done 1 {:printed "3" :approx? false :vars {:ans "3" :m-nonzero? false}}]]
                                    :model {:last "3"}}}
                     {:event [:noop] :expect {:model {:last "3"}}}]}
        r   (core/run-transcript t)]
    (is (:pass? r) (core/report r))
    (is (= [nil nil 1 nil] (mapv :synthetic (:steps r))) "one synthetic step after step 1")))


(deftest a-list-answer-binds-again-APR2-T5
  (is (= ["(def ans '(1 2))" "(reset! m '5x)"] (ev/definitions '{ans "(1 2)" m "5x"})))
  (let [[st [e]] (ev/handle (ev/new-double) [:eval/start 1 "(list 1 2)" {}])
        _ (is (= "(1 2)" (:printed (nth e 2))))
        [_ [e2]] (ev/handle st [:eval/start 2 "(count ans)" {}])]
    (is (= "2" (:printed (nth e2 2))))))

(deftest a-hung-oracle-ends-with-eval-double-APR2-T5
  (let [t0 (System/currentTimeMillis)
        ex (try (ev/handle (ev/new-double) [:eval/start 1 "(loop [] (recur))" {}] {:timeout-ms 500})
                nil (catch clojure.lang.ExceptionInfo e e))]
    (is (= :eval/double (:type (ex-data ex))))
    (is (< (- (System/currentTimeMillis) t0) 5000))))

(deftest the-memory-keeps-its-value-when-the-m-line-is-an-error-APR2-T5
  (let [[st e] (ev/answer '{:vars {m "5"}} [:eval/start 1 "(+ 1 1)" {}]
                          ["5" "2" "!! boom"])]
    (is (= '{ans "2" *1 "2" m "5"} (:vars st)))
    (is (= "2" (:printed (nth e 2))))))


(deftest bare-glob-tokens-are-wrapped-for-bb-exe-APR2-T5
  ;; Windows bb.exe expands a bare `*1` into file names; a token starting with `(` matches none.
  ;; Windows is not tested here: these tests check the argument and the real oracle's answer.
  (is (= ["(do *1)" "(do *)" "(do ?x)" "(do calc*)" "(do @*1)"]
         (map ev/oracle-arg ["*1" "*" "?x" "calc*" "@*1"])))
  (is (= ["(do *1)" "(do *1)" "(do *1)"] (map ev/oracle-arg ["*1 " " *1" "*1\n"])) "trimmed, then wrapped")
  (doseq [f ["*1 " " *1" "*1\n"]]
    (is (= ["#'user/ans" "nil" "0"] (ev/run-oracle ["(def ans 3)" f "@m"])) (pr-str f)))
  (is (= ["(+ *1 1)" "@m" "(+ 1 2)" "(def ans '(1 *))" "*1 *2" "*1,*2" "*1(+ 1 2)" "*1;c" "\"a*b\""]
         (map ev/oracle-arg ["(+ *1 1)" "@m" "(+ 1 2)" "(def ans '(1 *))" "*1 *2" "*1,*2" "*1(+ 1 2)" "*1;c" "\"a*b\""]))
      "several forms, comments and strings are not wrapped")
  (is (= ["#'user/ans" "nil" "0"] (ev/run-oracle ["(def ans 3)" "*1" "@m"]))
      "the wrapped *1 is one argument and gives one line, the value of *1")
  (is (= 2 (count (ev/run-oracle ["*" "@m"]))))
  (is (= ["!! trailing input" "0"] (ev/run-oracle ["*1 *2" "@m"])) "two forms stay an error"))

(deftest the-calculators-own-functions-and-error-texts-CLC1-T6
  (doseq [[src want] [["(sq 1.5)" "2.25"] ["(pow 2 10)" "1024"] ["(% 8.5)" "0.085"] ["(sqrt 9)" "3"]
                      ["(sqrt 4/9)" "2/3"] ["(sqrt 2)" "1.41421356237"]]]
    (is (= want (:printed (last (first (second (ev/handle (ev/new-double) [:eval/start 1 src {}])))))) src))
  (doseq [[src want] [["(/ 1 0)" "÷ by zero"] ["(sqrt -4)" "sqrt of a negative number"]
                      ["(pow 2 0.5)" "pow needs a whole exponent"] ["(pow 10 100000)" "too big"]]]
    (is (= [:eval/error 1 {:message want}] (first (second (ev/handle (ev/new-double) [:eval/start 1 src {}])))) src))
  (is (true? (:approx? (last (first (second (ev/handle (ev/new-double) [:eval/start 1 "(sqrt 2)" {}])))))))
  (is (false? (:approx? (last (first (second (ev/handle (ev/new-double) [:eval/start 1 "(sqrt 9)" {}]))))))))

(deftest what-the-app-is-told-of-the-session-CLC1-T6
  (doseq [[m want] [["0" false] ["0.00" false] ["-5" true] ["1/2" true] ["0E5" false] ["[1]" nil] [nil nil]]]
    (is (= {:ans nil :m-nonzero? want} (ev/report-vars (if m {'m m} {}))) m)))
