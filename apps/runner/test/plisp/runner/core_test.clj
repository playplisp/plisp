(ns plisp.runner.core-test
  "APR1-T0 red tests for APR1-T1 (apps/runner/CONTRACT.md §2–§4, §7)."
  (:require [babashka.fs :as fs]
            [clojure.string :as str]
            [clojure.test :refer [deftest is testing use-fixtures]]
            [plisp.runner.core :as core]))

(defn- eol
  "Output with \"\\r\\n\" turned into \"\\n\" (Windows println), so tests compare the same text."
  [s]
  (core/normalize-eol s))

(def counter-file "apps/runner/test/transcripts/counter.edn")

(deftest default-cx-is-128x64
  (is (= {:w 128 :h 64 :depth 1 :layout :tiny} (:screen core/default-cx))))

(deftest counter-passes
  (let [r (core/run-transcript (core/read-transcript counter-file))]
    (is (:pass? r) (core/report r))
    (is (= 5 (count (:steps r))))
    (is (every? #(= :pass (:status %)) (:steps r)))))

(deftest a-wrong-expectation-fails-with-a-diff
  (let [t (assoc-in (core/read-transcript counter-file) [:steps 1 :expect :model :n] 99)
        r (core/run-transcript t)
        s (get-in r [:steps 1])]
    (is (not (:pass? r)))
    (is (= :fail (:status s)))
    (is (= {:expected {:n 99 :w 128} :actual {:n 5 :w 128}} (get-in s [:diff :model])))
    (is (re-find #"(?s)step 1.*:model" (core/report r)))
    (is (= :pass (get-in r [:steps 2 :status])) "a mismatch is not an app error: later steps run")))

(deftest saved-is-only-in-init
  (let [seen (atom [])
        app  {:init   (fn [cx] (swap! seen conj (contains? cx :saved)) [{} []])
              :update (fn [m _ cx] (swap! seen conj (contains? cx :saved)) [m []])}
        r    (core/run-transcript {:app app :paths [] :steps [{:init {}} {:event [:x]}]})]
    (is (:pass? r))
    (is (= [true false] @seen))))

(deftest step-cx-merges-and-stays
  (let [nows (atom [])
        app  {:init   (fn [cx] (swap! nows conj (:now cx)) [{} []])
              :update (fn [m _ cx] (swap! nows conj (:now cx)) [m []])}]
    (core/run-transcript {:app app :paths []
                          :steps [{:init {}} {:event [:x] :cx {:now 7}} {:event [:x]}]})
    (is (= [0 7 7] @nows))))

(deftest alarm-step
  (let [app {:uses #{:badge}
             :on-alarm (fn [saved cx] [(assoc saved :fired (:now cx)) [[:badge/set :x]]])}
        r   (core/run-transcript {:app app :paths [] :cx {:now 9 :saved {:a 1}}
                                  :steps [{:alarm {} :expect {:saved {:a 1 :fired 9}
                                                             :effects [[:badge/set :x]]}}]})]
    (is (:pass? r) (core/report r))))

(deftest app-errors-stop-the-run
  (let [app {:init (fn [_] [{} []]) :update (fn [_ _ _] (throw (ex-info "boom" {})))}
        r   (core/run-transcript {:app app :paths []
                                  :steps [{:init {}} {:event [:x]} {:event [:y]}]})]
    (is (not (:pass? r)))
    (is (= [:pass :fail :skipped] (mapv :status (:steps r))))
    (is (= :app/crash (get-in r [:steps 1 :actual :error])))
    (is (string? (get-in r [:steps 1 :actual :message])))))

(deftest expected-error-passes
  (let [app {:init (fn [_] {:bad 1})}
        r   (core/run-transcript {:app app :paths []
                                  :steps [{:init {} :expect {:error :app/bad-return}}]})]
    (is (:pass? r) (core/report r))))

(declare tmp-files tmp-file)

(defn- run-runaway-in-child
  "Run a runaway app in its OWN bb process, through -main, and return [exit ms].
  A runaway handler's thread cannot be stopped on JDK 25: in-process it keeps a core busy and,
  when it realizes an infinite value, keeps growing the heap for the rest of the unit run (the
  CRT1 gate reached 10.6 GB). In a child process it dies when the child exits. `init-src` is the
  source of the app's :init fn; `expect` is the step's :expect map."
  [ns-name init-src timeout-ms expect]
  (let [dir (str (fs/create-temp-dir))
        _   (swap! tmp-files conj dir)
        seg (str/replace ns-name "-" "_")
        f   (tmp-file (pr-str {:app (symbol (str "plisp." ns-name ".app") "app") :paths [dir]
                               :timeout-ms timeout-ms :steps [{:init {} :expect expect}]}))]
    (fs/create-dirs (str dir "/plisp/" seg))
    (spit (str dir "/plisp/" seg "/app.clj")
          (str "(ns plisp." ns-name ".app) (def app {:init " init-src "})"))
    (let [t0 (System/currentTimeMillis)
          x  (core/-main f)]
      [x (- (System/currentTimeMillis) t0)])))

(deftest hung-handler-times-out
  (let [[x ms] (run-runaway-in-child "runloop" "(fn [_] (loop [] (recur)))" 200
                                     {:error :app/hung})]
    (is (= 0 x))
    (is (< ms 5000) "200 ms timeout plus one bb process start")))

(deftest format-errors
  (doseq [bad [{:paths [] :steps [{:init {}}]}                        ; no :app
               {:app 'a/b :paths [] :steps []}                         ; no steps
               {:app 'a/b :paths [] :steps [{:event [:x]}]}            ; event before init
               {:app 'a/b :paths [] :steps [{:init {} :event [:x]}]}]] ; two kinds in a step
    (is (= :transcript/format
           (try (core/run-transcript bad) nil
                (catch clojure.lang.ExceptionInfo e (:type (ex-data e)))))
        (pr-str bad))))

(deftest main-exit-codes
  (is (= 0 (core/-main counter-file)))
  (is (= 2 (core/-main)))
  (is (= 2 (core/-main "apps/runner/test/no-such-file.edn"))))

(defn- fmt-error
  "The :type of the ex-info thrown by read/run of t, or nil."
  [t]
  (try (core/run-transcript t) nil
       (catch clojure.lang.ExceptionInfo e (:type (ex-data e)))))

(def ^:private tmp-files (atom []))

(defn- tmp-file
  "Write text to a fresh temp .edn file (removed after the test); return its path."
  [text]
  (let [f (str (fs/create-temp-file {:suffix ".edn"}))]
    (swap! tmp-files conj f)
    (spit f text)
    f))

(def ^:private real-lint-run! core/lint-run!)

(use-fixtures :once
  ;; In-process -main calls end in (lint-run! files); keep them quiet. The 2-arity (explicit
  ;; supported path) stays real so the lint tests work.
  (fn [t] (with-redefs [core/lint-run! (fn [files & more]
                                         (when more (apply real-lint-run! files more)))]
            (t))))

(use-fixtures :each
  (fn [t] (try (t) (finally (run! fs/delete-tree @tmp-files) (reset! tmp-files [])))))

(deftest bless-writes-expect-and-returns-0
  (let [f (tmp-file (pr-str {:app 'plisp.counter.app/counter
                             :paths ["apps/runner/test-apps/counter/src"]
                             :steps [{:init {}} {:event [:wheel/turn 3]}]}))]
    (is (= 0 (core/-main "--bless" f)))
    (let [t (core/read-transcript f)]
      (is (= {:n 0 :w 128} (get-in t [:steps 0 :expect :model])))
      (is (= {:n 3 :w 128} (get-in t [:steps 1 :expect :model])))
      (is (not (str/includes? (slurp f) "#:")) "plain EDN, no namespace maps"))
    (is (= 0 (core/-main f)))))

(deftest failing-transcript-exits-1
  (let [f (tmp-file (pr-str {:app 'plisp.counter.app/counter
                             :paths ["apps/runner/test-apps/counter/src"]
                             :steps [{:init {} :expect {:model {:n 99}}}]}))]
    (is (= 1 (core/-main f)))))

(deftest load-failed
  (is (= :load/failed
         (get-in (core/run-transcript {:app 'plisp.absent.app/x :paths ["nowhere"]
                                       :steps [{:init {}}]})
                 [:steps 0 :actual :error]))
      "a missing app namespace is :load/failed, not :load/missing-ref")
  (is (= :load/failed
         (get-in (core/run-transcript {:app 'plisp.counter.app/no-such-var
                                       :paths ["apps/runner/test-apps/counter/src"]
                                       :steps [{:init {}}]})
                 [:steps 0 :actual :error])))
  (is (= :load/failed
         (get-in (core/run-transcript {:app 'clojure.core/inc :paths [] :steps [{:init {}}]})
                 [:steps 0 :actual :error]))))

(deftest load-missing-ref-still-works
  (is (= :load/missing-ref
         (get-in (core/run-transcript
                  (core/read-transcript "apps/runner/test/transcripts/errors/missing-ref.edn"))
                 [:steps 0 :actual :error]))))

(deftest alarm-without-handler-crashes
  (let [r (core/run-transcript {:app {} :paths [] :steps [{:alarm {}}]})]
    (is (= :app/crash (get-in r [:steps 0 :actual :error])))))

(deftest alarm-saved-is-not-written-back
  (let [seen (atom [])
        app  {:on-alarm (fn [saved cx] (swap! seen conj (:saved cx)) [(assoc saved :x 1) []])}]
    (core/run-transcript {:app app :paths [] :cx {:saved {:a 1}} :steps [{:alarm {}} {:alarm {}}]})
    (is (= [{:a 1} {:a 1}] @seen))))

(deftest event-after-alarm-is-a-format-error
  (is (= :transcript/format
         (fmt-error {:app {} :paths [] :steps [{:alarm {}} {:event [:x]}]}))))

(deftest read-is-plain-edn
  (doseq [text ["{:app a/b :paths [] :steps [{:init {}}]} junk"
                "{:app a/b :paths [] :steps [{:init {}}]} {}"
                "{:app a/b :paths [] :steps [{:init {}} {:event [:key :k/7]}]}"
                "{:app a/b :paths [] :steps [{:init @x}]}"
                "{:app a/b :paths [] :steps [{:init #\"re\"}]}"
                "{:app a/b :paths [] :steps [{:init `x}]}"]]
    (is (= :transcript/format
           (try (core/read-transcript (tmp-file text)) nil
                (catch clojure.lang.ExceptionInfo e (:type (ex-data e)))))
        text)))

(deftest lazy-results-count-toward-the-timeout
  (doseq [[nm src] [["lazysleep" "(fn [_] [{:m (lazy-seq (Thread/sleep 3000) [1])} []])"]
                    ["lazyrange" "(fn [_] [{:m (range)} []])"]]]
    (let [[x ms] (run-runaway-in-child nm src 200 {:error :app/hung})]
      (is (= 0 x) nm)
      (is (< ms 5000) nm))))

(deftest load-is-timed
  ;; A hung load keeps bb's require lock, so run it in its own process (as ap:run does).
  (let [dir (str (fs/create-temp-dir))
        _   (swap! tmp-files conj dir)
        f   (tmp-file (pr-str {:app 'plisp.hangload.app/app :paths [dir] :timeout-ms 300
                               :steps [{:init {} :expect {:error :app/hung}}]}))]
    (fs/create-dirs (str dir "/plisp/hangload"))
    (spit (str dir "/plisp/hangload/app.clj")
          "(ns plisp.hangload.app) (def x (loop [] (recur))) (def app {:init (fn [_] [{} []])})")
    (is (= 0 (core/-main f)))))

(deftest bad-shapes-are-format-errors
  (let [ok {:app {} :paths [] :steps [{:init {}}]}]
    (doseq [bad [(assoc-in ok [:steps 0 :expect] [:model 1])
                 (assoc-in ok [:steps 0 :cx] 5)
                 (assoc ok :timeout-ms "10")
                 (dissoc ok :paths)
                 (assoc ok :paths "src")]]
      (is (= :transcript/format (fmt-error bad)) (pr-str bad)))))

(deftest expect-error-ignores-message
  (let [app {:init (fn [_] (throw (ex-info "boom" {})))}
        r   (core/run-transcript {:app app :paths []
                                  :steps [{:init {} :expect {:error :app/crash :message "other"}}]})]
    (is (:pass? r))
    (is (re-find #"boom" (core/report r)) "report prints the actual message")))

(deftest runs-are-isolated-per-file
  (let [bare (tmp-file (pr-str {:app 'plisp.counter.app/counter :paths []
                                :steps [{:init {}}]}))]
    (is (= 1 (core/-main bare)) "alone it fails")
    (is (= 1 (core/-main "apps/runner/test/transcripts/counter.edn" bare))
        "and it still fails after counter.edn")
    (is (= 2 (core/-main (tmp-file "nonsense") "apps/runner/test/transcripts/counter.edn"))
        "a bad file does not stop later files")))

(defn- probe-file
  "A transcript file for an app (in plisp.probe.app, a temp source dir) whose :update runs body."
  [body]
  (let [dir (str (fs/create-temp-dir))]
    (swap! tmp-files conj dir)
    (fs/create-dirs (str dir "/plisp/probe"))
    (spit (str dir "/plisp/probe/app.clj")
          (str "(ns plisp.probe.app) (def app {:init (fn [_] [{} []]) :update (fn [m _ _] " body ")})"))
    (tmp-file (pr-str {:app 'plisp.probe.app/app :paths [dir]
                       :steps [{:init {}} {:event [:x]}]}))))

(deftest odd-child-exits-are-failures
  (is (= 1 (core/-main (probe-file "(System/exit 3)"))) "exit 3")
  (is (= 1 (core/-main (probe-file "(System/exit 0)"))) "exit 0 with no report line")
  (is (= 1 (:exit (core/run-isolated false (probe-file "(System/exit 3)")))))
  (is (re-find #"exited with code 3" (:out (core/run-isolated false (probe-file "(System/exit 3)")))))
  (is (re-find #"without a report" (:out (core/run-isolated false (probe-file "(System/exit 0)"))))))

(deftest unqualified-app-is-a-format-error
  (is (= :transcript/format (fmt-error {:app 'probe :paths [] :steps [{:init {}}]}))))

(deftest bad-return-message-is-bounded
  (let [[x _] (run-runaway-in-child "badrange" "(fn [_] {:bad (range)})" 500
                                    {:error :app/bad-return})]
    (is (= 0 x))))

(deftest bless-refuses-non-edn
  (let [text (pr-str {:app 'plisp.probe.app/app :paths [] :steps [{:init {}}]})
        f    (tmp-file text)
        app  {:init (fn [_] [{:o (Object.)} []])}
        t    {:app app :paths [] :steps [{:init {}}]}
        bless! @#'core/bless!]
    (is (thrown? clojure.lang.ExceptionInfo
                 (bless! f t (core/run-transcript t))))
    (is (= text (slurp f)) "nothing written")))

(deftest app-output-cannot-join-the-report
  (doseq [call ["(do (print \"dbg\") [m []])" "(do (binding [*out* *err*] (print \"dbg\")) [m []])"]]
    (let [f (probe-file call)
          r (core/run-isolated false f)]
      (is (= 0 (:exit r)) (:out r))
      (is (not (re-find #"@@APR1" (:out r)))))))

(deftest bless-refuses-values-that-read-back-differently
  (let [app  {:init (fn [_] [{:v [(keyword "x y")]} []])}
        t    {:app app :paths [] :steps [{:init {}}]}
        f    (tmp-file (pr-str t))
        bless! @#'core/bless!
        before (slurp f)]
    (is (thrown? clojure.lang.ExceptionInfo (bless! f t (core/run-transcript t))))
    (is (= before (slurp f)))))

(deftest missing-bb-is-exit-2
  (let [f (tmp-file (pr-str {:app {} :paths [] :steps [{:init {}}]}))]
    (with-redefs [core/bb-executable (constantly "/no/such/bb")]
      (let [r (core/run-isolated false f)]
        (is (= 2 (:exit r)))
        (is (str/includes? (:out r) f))))))

;; ---- APR1-T4: host checks in the loop

(defn- first-error [app step]
  (get-in (core/run-transcript {:app app :paths [] :steps [{:init {}} step]}) [:steps 1 :actual]))

(deftest host-checks-order-effects-subs-view
  ;; the model says what is wrong, so init (model {}) is clean and the :event step is not
  (let [app (fn [bad]
              {:uses #{}
               :init (fn [_] [{} []])
               :update (fn [_ _ _] [{:bad bad} (if (= bad :fx) [[:badge/set :x]] [])])
               :subs (fn [m] (if (#{:fx :subs} (:bad m)) {:frames 99} {}))
               :view (fn [m _] (if (:bad m) [[:nonsense]] []))})]
    (is (= :effect/not-allowed (:error (first-error (app :fx) {:event [:x]}))) "effects first")
    (is (= :subs/bad (:error (first-error (app :subs) {:event [:x]}))) "then subs")
    (is (= :draw/unknown-command (:error (first-error (app :view) {:event [:x]}))) "then view")
    (is (string? (:message (first-error (app :fx) {:event [:x]}))))))

(deftest host-check-failure-in-init-stops-the-run
  (let [r (core/run-transcript {:app {:init (fn [_] [{} [[:nope]]])} :paths []
                                :steps [{:init {}} {:event [:x]}]})]
    (is (= :effect/unknown (get-in r [:steps 0 :actual :error])))
    (is (= :skipped (get-in r [:steps 1 :status])))))

;; ---- APR1-T4: subset lint

(deftest lint-run-warns-once-when-supported-is-absent
  (let [out (with-out-str (core/lint-run! [counter-file] "/no/such/supported.edn"))]
    (is (= (str core/absent-warning "\n") (eol out)))))

(deftest lint-run-lists-missing-vars-from-a-temp-supported-file
  (let [sup (tmp-file (pr-str {:vars ['clojure.core/map]}))
        res (atom nil)
        out (with-out-str (reset! res (core/lint-run! [counter-file] sup)))]
    (is (seq (:missing @res)))
    (is (not (str/includes? out "absent")))
    (is (str/includes? out "subset lint: warning"))
    (is (not (str/includes? out "clojure.core/map ")) "supported vars are not listed")
    (let [all (tmp-file (pr-str {:vars (:missing @res)}))
          out2 (with-out-str (reset! res (core/lint-run! [counter-file] all)))]
      (is (= [] (:missing @res)))
      (is (= "" (eol out2))))))

;; ---- APR1-T4: result marker nonce, marker stripping, report shape

(deftest a-fake-marker-does-not-pass
  (let [f (probe-file "(do (println \"\\n@@APR1-RESULT wrong 0 x\") (System/exit 0))")
        r (core/run-isolated false f)]
    (is (= 1 (:exit r)))
    (is (re-find #"without a report" (:out r)))))

(deftest only-the-childs-own-marker-is-stripped
  (let [f (probe-file "(do (print \"dbg @@APR1-RESULT wrong 0 x\") [m []])")
        r (core/run-isolated false f)]
    (is (= 0 (:exit r)) (:out r))
    (is (str/includes? (:out r) "dbg @@APR1-RESULT wrong 0 x"))
    (is (not (re-find #"@@APR1-RESULT [0-9a-f-]{36}" (:out r))))))

(deftest report-has-no-trailing-blank-line-and-shows-the-given-path
  (let [r (core/run-isolated false counter-file)]
    (is (= 0 (:exit r)))
    (is (str/starts-with? (:out r) (str counter-file ": PASS")))
    (is (str/ends-with? (eol (:out r)) "skipped\n"))
    (is (not (str/ends-with? (eol (:out r)) "\n\n")))))

(deftest lint-run-supported-file-without-vars
  (let [out (with-out-str (core/lint-run! [counter-file] (tmp-file "{}")))]
    (is (= (str core/no-vars-warning "\n") (eol out)))))

(deftest label-is-only-parsed-with-one
  (let [out (atom nil)
        code (atom nil)]
    (reset! out (eol (with-out-str (reset! code (core/-main "--label" counter-file)))))
    (is (= 2 @code) "an unreadable file is exit 2, not usage")
    (is (re-find #"--label: cannot read" @out) "--label is taken as a file")
    (is (str/includes? @out (str counter-file ": PASS")) "counter.edn still runs")))

(deftest child-output-with-crlf-endings
  (let [nonce "abc-123"
        out   (str "dbg line\r\n\r\n@@APR1-RESULT " nonce " 0 apps\\runner\\x.edn\r\n")
        strip @#'core/strip-marker
        res   @#'core/child-result]
    (is (= 0 (res nonce out)))
    (is (= "dbg line\r\n" (str/replace (strip nonce out) "\n" "\r\n")) "marker and its blank line go")
    (is (= "dbg line\n" (strip nonce out)))
    (is (nil? (res "other" out)) "a wrong nonce still does not count")
    (is (= [0 nil] (@#'core/child-code "f" nonce 0 out)))))

(deftest caps-is-a-map-APR2-T5
  (is (= {} (:caps core/default-cx)))
  (let [ok {:app {} :paths [] :steps [{:init {}}]}]
    (doseq [bad [(assoc ok :cx {:caps #{:x}})
                 (assoc ok :cx {:caps [:x]})
                 (assoc-in ok [:steps 0 :cx] {:caps #{}})]]
      (is (= :transcript/format (fmt-error bad)) (pr-str bad)))
    (is (nil? (fmt-error (assoc ok :cx {:caps {:x 1}}))))))

(deftest eval-key-is-validated-APR2-T5
  (let [ok {:app {} :paths [] :steps [{:init {}}]}]
    (is (= :transcript/format (fmt-error (assoc ok :eval :auto))))
    (is (= :transcript/format (fmt-error (assoc-in ok [:steps 0 :expect-eval] {:events []}))))
    (is (= :transcript/format (fmt-error (assoc (assoc-in ok [:steps 0 :expect-eval] 5) :eval :oracle))))
    (is (nil? (fmt-error (assoc ok :eval :manual))))))

(deftest classpath-dirs-do-not-depend-on-the-cwd-APR2-T5
  (let [abs-dir (str (fs/absolutize (fs/path "abs-dir-test")))
        dirs    (#'core/classpath-dirs ["apps/counter/src" abs-dir])
        same?   (fn [a b] (= (fs/normalize (fs/path a)) (fs/normalize (fs/path b))))]
    (is (every? fs/absolute? dirs))
    (is (same? (fs/path (core/repo-root) "apps" "counter" "src") (first dirs)))
    (is (same? abs-dir (second dirs)) "an absolute path stays as it is")
    (is (same? (fs/path (core/repo-root) "apps" "runner" "doubles") (nth dirs 2)))))