(ns plisp.runner.spec-test
  "APR2-T0 red tests for APR2-T5: ap:spec (apps/runner/CONTRACT.md §9) and the key-token map
  (apps/calc/CONTRACT.md §4.2). Token sources: calc-core/src/editor.rs `parse_notation`,
  calc-core/src/transcript.rs `parse_steps`, docs/CONTRACTS.md §12.2, §15.2 (CW = Turn(-1)), §15.7."
  (:require [babashka.fs :as fs]
            [clojure.test :refer [deftest is testing]]
            [plisp.runner.spec :as spec]))

(defn- k [& ks] (mapv (fn [x] [:key x]) ks))

(defn- format-error? [type f]
  (try (f) false (catch clojure.lang.ExceptionInfo e (= type (:type (ex-data e))))))

(deftest keycaps-and-digit-runs
  (is (= (k :k/open :k/add :k/d1 :k/spc :k/d2 :k/eq) (spec/notation->items "( + 1 SPC 2 =")))
  ;; `2.49` -> 2 . 4 9 (§12.2 digit runs)
  (is (= (k :k/d2 :k/dot :k/d4 :k/d9 :k/d1 :k/d0 :k/d0 :k/d0) (spec/notation->items "2.49 1000")))
  (is (= (k :k/ans :k/c :k/del :k/mr :k/mplus :k/sqrt :k/shift :k/close :k/dot)
         (spec/notation->items "ANS C DEL MR M+ √ SHIFT ) ."))))

(deftest keycap-glyphs-and-ascii-aliases
  (is (= (k :k/mul :k/mul :k/div :k/div :k/sub :k/sub) (spec/notation->items "× * ÷ / − -"))))

(deftest ac-and-shift-glued-to-a-keycap
  (is (= (k :k/shift :k/c :k/shift :k/dot :k/shift :k/sub :k/shift :k/mul)
         (spec/notation->items "AC SHIFT. SHIFT− SHIFT×"))))

(deftest wheel-tokens
  ;; §15.2/§15.7: CW = Turn(-1) (cursor right), CCW = Turn(+1); CWn = n turns of 1; PRESS = CLICK.
  ;; CADR-0106 decision 17: a bare token is the right wheel.
  (is (= [[:wheel/turn -1 :right] [:wheel/turn 1 :right] [:wheel/turn 1 :right]
          [:wheel/click :right] [:wheel/click :right] [:wheel/double-click :right]
          [:wheel/turn 3 :right] [:wheel/turn -1 :right]]
         (spec/notation->items "CW CCW2 PRESS CLICK DCLICK TURN+3 TURN-1"))))

(deftest wheel-tokens-with-a-side
  (is (= [[:wheel/turn -1 :left] [:wheel/turn -1 :left] [:wheel/turn 1 :right]
          [:wheel/click :left] [:wheel/click :right] [:wheel/double-click :left]
          [:wheel/turn -2 :left]]
         (spec/notation->items "L:CW2 R:CCW L:PRESS R:CLICK L:DCLICK L:TURN-2")))
  (doseq [bad ["L:7" "R:AC" "L:WAIT50" "L:HOLD-C" "L:" "R:X" "L:R:CW" "l:CW"]]
    (is (= :spec/format (try (spec/notation->items bad) nil
                             (catch clojure.lang.ExceptionInfo e (:type (ex-data e)))))
        bad))
  (is (= :spec/shell-only (try (spec/notation->items "L:LONG") nil
                               (catch clojure.lang.ExceptionInfo e (:type (ex-data e)))))))

(deftest hold-c-and-wait-are-bridge-directives
  (is (= [[:spec/hold-c] [:spec/wait 700] [:key :k/c]] (spec/notation->items "HOLD-C WAIT700 C"))))

(deftest unknown-and-shell-only-tokens
  (is (format-error? :spec/format #(spec/notation->items "FOO")))
  (is (format-error? :spec/format #(spec/notation->items "TURN+0")))
  (is (format-error? :spec/format #(spec/notation->items "SHIFTX")))
  (doseq [t ["LONG" "RELEASE" "RELEASE-2" "BOOT" "PLUG" "UNPLUG" "FULL" "BATTERY80"]]
    (is (format-error? :spec/shell-only #(spec/notation->items t)) t)))

(def toml-text
  "# a comment
[[case]]
name = \"one\"
keys = \"( + 1 SPC 1 =\"
screen = \"(+ 1 1)\"
result = '2'

[[session]]
name = \"s\"

[[session.case]]
name = \"a\"
keys = \"1 =\"   # trailing comment
history = 1

[[session.case]]
name = \"b\"
keys = \"AC\"
power_cycle_before = true
screen = \"say \\\"hi\\\"\"
")

(deftest the-toml-subset
  (is (= [{:name "one" :session? false
           :cases [{:name "one" :keys "( + 1 SPC 1 =" :screen "(+ 1 1)" :result "2"}]}
          {:name "s" :session? true
           :cases [{:name "a" :keys "1 =" :history 1}
                   {:name "b" :keys "AC" :power-cycle-before true :screen "say \"hi\""}]}]
         (spec/parse-keys-toml toml-text)))
  (is (format-error? :spec/format #(spec/parse-keys-toml "[[other]]\nname = \"x\"\n")))
  (is (format-error? :spec/format #(spec/parse-keys-toml "[[case]]\nname = \"x\"\ncolour = \"red\"\n"))))

(deftest every-tests-keys-file-parses
  (doseq [f (fs/glob "tests/keys" "*.toml")]
    (testing (str f)
      (is (seq (spec/parse-keys-toml (slurp (str f))))))))

(def c1 {:name "x" :keys "1 =" :screen "1" :result "1" :history 1})

(deftest judge-pass-and-fail
  (is (= :pass (:status (spec/judge c1 {:screen "1" :result "1" :history 1} nil))))
  (let [j (spec/judge c1 {:screen "2" :result "1" :history 1} nil)]
    (is (= :fail (:status j)))
    (is (= {:screen {:expected "1" :actual "2"}} (:diff j))))
  ;; a field the case does not name is not compared
  (is (= :pass (:status (spec/judge {:name "y" :keys "1" :screen "1"}
                                    {:screen "1" :result "junk" :history 9} nil))))
  (is (= :fail (:status (spec/judge c1 {:error {:error :app/crash :message "boom"}} nil)))))

(deftest judge-pending-rules
  (testing "a result-only reason relaxes the result, never the screen"
    (is (= :pending (:status (spec/judge c1 {:screen "1" :result "1N" :history 1} :needs-num-format))))
    (is (= :fail (:status (spec/judge c1 {:screen "9" :result "1N" :history 1} :needs-num-format)))))
  (testing "an all-field reason relaxes every field mismatch"
    (is (= :pending (:status (spec/judge c1 {:screen "9" :result "9" :history 0} :needs-persistence))))
    (is (= :fail (:status (spec/judge c1 {:error {:error :app/crash :message "x"}} :system-off)))
        "an app error is never pending (CONTRACT.md §9.5)"))
  (testing "a pending case that matches passes and is stale"
    (let [j (spec/judge c1 {:screen "1" :result "1" :history 1} :needs-error-text)]
      (is (= :pass (:status j)))
      (is (:stale? j)))))

(deftest the-fixed-reason-list
  (is (= #{:needs-result-views :needs-num-format :needs-error-text :needs-calc-builtins
           :pending-in-rust :needs-persistence :system-off :blocked-by :shell-only}
         spec/pending-reasons)))

(deftest the-pending-table-is-checked
  (let [f (str (fs/create-temp-file {:prefix "spec-pending" :suffix ".edn"}))]
    (try
      (spit f "{\"shift-hold-c-is-ac-not-off\" :needs-result-views \"s/a\" :system-off}")
      (is (= {"shift-hold-c-is-ac-not-off" :needs-result-views "s/a" :system-off} (spec/read-pending f)))
      (spit f "{\"x\" :because}")
      (is (format-error? :spec/format #(spec/read-pending f)))
      (spit f "{\"x\" :blocked-by}")
      (is (format-error? :spec/format #(spec/read-pending f)) ":blocked-by is ap:spec's own")
      (finally (fs/delete-if-exists f))))
  (is (= {} (spec/read-pending "/nonexistent/spec-pending.edn"))))


(deftest an-app-error-is-never-pending-or-blocked-APR2-T5
  (is (= :fail (:status (spec/judge c1 {:error {:error :app/crash :message "x"}} :needs-persistence))))
  (let [fake-ns (create-ns 'spec-test-fake)
        _ (intern fake-ns 'app {:uses #{} :init (fn [_] [{} []])
                                :update (fn [m ev _] (if (= ev [:key :k/c]) (throw (Exception. "boom")) [m []]))})
        _ (intern fake-ns 'screen (fn [_] ["" ""]))
        f (str (fs/create-temp-file {:prefix "spec" :suffix ".toml"}))
        pf (str (fs/create-temp-file {:prefix "pend" :suffix ".edn"}))]
    (try
      (spit f (str "[[session]]\nname = \"s\"\n"
                   "[[session.case]]\nname = \"a\"\nkeys = \"=\"\nresult = \"WRONG\"\n"
                   "[[session.case]]\nname = \"b\"\nkeys = \"C\"\nscreen = \"\"\n"
                   "[[session.case]]\nname = \"c\"\nkeys = \"1\"\nresult = \"x\"\n"))
      (testing "a crash after a blocked case stays a fail"
        (spit pf "{\"s/a\" :needs-result-views}")
        (let [r (spec/run-spec {:files [f] :pending-file pf :app 'spec-test-fake/app :screen 'spec-test-fake/screen})]
          (is (= [:pending :fail :fail] (mapv :status (:cases r))))
          (is (= 2 (get-in r [:counts :fail])))))
      (testing "a crash under :system-off stays a fail"
        (spit pf "{\"s/b\" :system-off}")
        (let [r (spec/run-spec {:files [f] :pending-file pf :app 'spec-test-fake/app :screen 'spec-test-fake/screen})]
          (is (= :fail (:status (second (:cases r)))))))
      (finally (fs/delete-if-exists f) (fs/delete-if-exists pf)))))

(deftest power-cycle-cases-run-through-the-store-CLC1-T6
  (let [ran (atom [])
        fake-ns (create-ns 'spec-test-fake2)
        _ (intern fake-ns 'app {:uses #{} :store {:k 64}
                                :init (fn [cx] (swap! ran conj [:init (:saved cx)]) [{:n (get (:saved cx) :k 0)} []])
                                :update (fn [m ev _]
                                          (swap! ran conj ev)
                                          (if (= :power/sleeping (first ev))
                                            [m [[:store/put :k (:n m)]]]
                                            [(update m :n inc) []]))})
        _ (intern fake-ns 'screen (fn [m] [(str (:n m)) ""]))
        f (str (fs/create-temp-file {:prefix "spec" :suffix ".toml"}))
        pf (str (fs/create-temp-file {:prefix "pend" :suffix ".edn"}))]
    (try
      (spit f (str "[[session]]
name = \"s\"
"
                   "[[session.case]]
name = \"a\"
keys = \"2\"
screen = \"1\"
"
                   "[[session.case]]
name = \"b\"
keys = \"3\"
power_cycle_before = true
screen = \"2\"
"))
      (spit pf "{}")
      (is (= [:pass :pass]
             (mapv :status (:cases (spec/run-spec {:files [f] :pending-file pf :app 'spec-test-fake2/app
                                                   :screen 'spec-test-fake2/screen})))))
      (is (= [[:init {}] [:key :k/d2] [:power/sleeping] [:init {:k 1}] [:key :k/d3]] @ran))
      (finally (fs/delete-if-exists f) (fs/delete-if-exists pf)))))

(deftest a-case-that-compares-nothing-is-a-format-error-APR2-T5
  (is (format-error? :spec/format #(spec/parse-keys-toml "[[case]]\nname = \"x\"\nkeys = \"1\"\n")))
  (is (format-error? :spec/format
                     #(spec/parse-keys-toml "[[session]]\nname = \"s\"\n[[session.case]]\nname = \"x\"\nkeys = \"1\"\n")))
  (is (seq (spec/parse-keys-toml "[[case]]\nname = \"x\"\nkeys = \"1\"\nhistory = 0\n"))))

(deftest a-blocked-case-prints-its-hidden-diff-APR2-T5
  (let [fake-ns (create-ns 'spec-test-fake3)
        _ (intern fake-ns 'app {:uses #{} :init (fn [_] [{} []]) :update (fn [m _ _] [m []])})
        _ (intern fake-ns 'screen (fn [_] ["" ""]))
        f (str (fs/create-temp-file {:prefix "spec" :suffix ".toml"}))
        pf (str (fs/create-temp-file {:prefix "pend" :suffix ".edn"}))]
    (try
      (spit f (str "[[session]]\nname = \"s\"\n"
                   "[[session.case]]\nname = \"a\"\nkeys = \"1\"\nresult = \"WRONG\"\n"
                   "[[session.case]]\nname = \"b\"\nkeys = \"2\"\nscreen = \"HIDDEN\"\n"))
      (spit pf "{\"s/a\" :needs-result-views}")
      (let [r (spec/run-spec {:files [f] :pending-file pf :app 'spec-test-fake3/app :screen 'spec-test-fake3/screen})
            out (spec/report r)]
        (is (= [:pending :pending] (mapv :status (:cases r))))
        (is (re-find #"s/b blocked-by \(s/a\), hidden diff:\n\s+screen expected \"HIDDEN\" actual \"\"" out) out))
      (finally (fs/delete-if-exists f) (fs/delete-if-exists pf)))))
