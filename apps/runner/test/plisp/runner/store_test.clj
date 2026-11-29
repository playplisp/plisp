(ns plisp.runner.store-test
  "CRT1-T0 red tests for CRT1-T2: the store double (apps/runner/CONTRACT.md §10; CADR-0058).
  One test per rule. The store transcripts are in apps/runner/test/transcripts/store/ (CRT1-T2
  moved them there when core ran them); the gate runs them."
  (:require [clojure.string :as str]
            [clojure.test :refer [deftest is testing]]
            [plisp.runner.core :as core]
            [plisp.runner.store :as store]))

(def manifest {:id :plisp/saver :store {:k1 64 :k2 64}})

(defn- st [store carried & [held]] {:store store :carried carried :held (or held [])})

(deftest new-store-is-empty-of-carry
  (is (= {:store {:a 1} :carried [] :held []} (store/new-store {:a 1}))))

(deftest the-reason-of-a-control
  ;; §10.4: true -> :refused; a keyword -> itself; nil, {} or false -> not refused.
  (is (= :refused (store/reason {:refuse true})))
  (is (= :full (store/reason {:refuse :full})))
  (is (nil? (store/reason nil)))
  (is (nil? (store/reason {})))
  (is (nil? (store/reason {:refuse false}))))

(deftest a-calls-transaction-is-its-store-effects
  ;; §10.3: other effects are ignored; a later write to a key replaces it in place.
  (is (= [[:store/put :k1 1] [:store/delete :k2]]
         (store/call-tx [[:sfx :eat] [:store/put :k1 0] [:store/delete :k2] [:store/put :k1 1]])))
  (is (= [] (store/call-tx [[:alarm/set 5] [:log "x"]]))))

(deftest merge-keeps-carried-keys-first
  ;; CADR-0058 Decision 1: carried keys first in their order, then the new keys; a later
  ;; write wins and keeps the key's place.
  (let [carried [[:store/put :k2 :b1] [:store/put :k1 :a1]]]
    (is (= [[:store/put :k2 :b1] [:store/put :k1 :a2] [:store/put :k3 :c]]
           (store/merge-tx carried [[:store/put :k1 :a2] [:store/put :k3 :c]])))
    (is (= [[:store/delete :k2] [:store/put :k1 :a1]]
           (store/merge-tx carried [[:store/delete :k2]])))
    (is (= [:k2 :k1] (store/tx-keys carried)))))

(deftest commit-applies-puts-and-deletes
  (is (= {:k1 :a1 :k3 3}
         (store/commit {:k1 :a0 :k2 :b0} [[:store/put :k1 :a1] [:store/delete :k2] [:store/put :k3 3]]))))

(deftest saved-holds-the-declared-keys-only
  ;; §10.7.
  (is (= {:k1 1} (store/saved (st {:k1 1 :other 2} []) manifest)))
  (is (= {} (store/saved (st {:k1 1} []) {:store :not-a-map}))))

(deftest a-committed-call-clears-the-carry
  ;; CADR-0058 Decision 4: the next transaction is the carry plus the new writes; it commits.
  (let [r (store/handle-call (st {:k1 :a0 :k2 :b0} [[:store/put :k2 :b1]])
                             {:app-id :plisp/saver :event [:put :k1 :a2]
                              :effects [[:store/put :k1 :a2]] :control nil})]
    (is (= (st {:k1 :a2 :k2 :b1} []) (:state r)))
    (is (nil? (:refused r)))
    (is (= [] (:notices r)))
    (is (= [] (:deliver r)))))

(deftest a-refused-call-carries-and-tells-the-app-and-the-shell
  ;; CADR-0058 Decision 1, 2, 4.
  (let [r (store/handle-call (st {:k1 :a0} [])
                             {:app-id :plisp/saver :event [:put2 :a1 :b1]
                              :effects [[:store/put :k1 :a1] [:store/put :k2 :b1]]
                              :control {:refuse :full}})]
    (is (= (st {:k1 :a0} [[:store/put :k1 :a1] [:store/put :k2 :b1]]) (:state r)))
    (is (= [[:k1 :k2] :full] (:refused r)))
    (is (= [[:sys/store-refused :plisp/saver [:k1 :k2] :full]] (:notices r)))
    (is (= [[:store/refused [:k1 :k2] :full]] (:deliver r)))))

(deftest no-store-effect-no-transaction
  ;; §10.3: a control on a call with no transaction does nothing.
  (let [s (st {:k1 :a0} [[:store/put :k1 :a1]])
        r (store/handle-call s {:app-id :plisp/saver :event [:noop] :effects [[:sfx :x]]
                                :control {:refuse true}})]
    (is (= s (:state r)))
    (is (nil? (:refused r)))
    (is (= [] (:notices r) (:deliver r)))))

(deftest suspend-and-sleep-retry-the-carry-alone
  ;; CADR-0058 Decision 4: a retry after [:app/suspend] or [:power/sleeping] calls with no store
  ;; effect; a refused retry gives the shell event only and keeps the carry.
  (doseq [ev [[:app/suspend] [:power/sleeping]]]
    (testing (str ev)
      (let [s (st {:k1 :a0} [[:store/put :k1 :a1]])
            ok (store/handle-call s {:app-id :plisp/saver :event ev :effects [] :control nil})
            no (store/handle-call s {:app-id :plisp/saver :event ev :effects [] :control {:refuse true}})]
        (is (= (st {:k1 :a1} []) (:state ok)))
        (is (= [] (:notices ok) (:deliver ok)))
        (is (= s (:state no)))
        (is (= [[:k1] :refused] (:refused no)))
        (is (= [[:sys/store-refused :plisp/saver [:k1] :refused]] (:notices no)))
        (is (= [] (:deliver no)))))))

(deftest a-refusal-at-suspend-or-sleep-is-held
  ;; CADR-0058 Decision 5: the app event waits for [:app/resume].
  (let [r (store/handle-call (st {} [])
                             {:app-id :plisp/saver :event [:power/sleeping]
                              :effects [[:store/put :k1 1]] :control {:refuse true}})]
    (is (= [] (:deliver r)))
    (is (= [[:store/refused [:k1] :refused]] (:held (:state r))))
    (is (= [(st {} [[:store/put :k1 1]]) [[:store/refused [:k1] :refused]]]
           (store/take-held (:state r))))))

(deftest the-carry-ends-with-the-model
  ;; CADR-0058 Decision 4: a last retry; refused -> dropped with a notice; held events dropped.
  (let [s (st {:k1 :a0} [[:store/put :k1 :a1]] [[:store/refused [:k1] :refused]])]
    (is (= {:state (st {:k1 :a1} []) :notices []} (store/end-model s :plisp/saver nil)))
    (is (= {:state (st {:k1 :a0} [])
            :notices [[:sys/store-refused :plisp/saver [:k1] :full]]}
           (store/end-model s :plisp/saver {:refuse :full})))
    (is (= {:state (st {:k1 :a0} []) :notices []}
           (store/end-model (st {:k1 :a0} []) :plisp/saver {:refuse true})))))

(deftest an-alarm-transaction-is-the-saved-diff
  ;; §10.8: puts for new or changed values, deletes for removed keys, ordered by pr-str.
  (is (= [[:store/delete :a] [:store/put :b 2] [:store/put :c 3]]
         (store/alarm-tx {:a 1 :b 1 :d 4} {:b 2 :c 3 :d 4}))))

(deftest a-refused-alarm-is-dropped
  ;; CADR-0058 Decision 4 "A headless alarm".
  (let [s (st {:k2 5} [])
        ok (store/handle-alarm s {:app-id :plisp/saver :saved-in {:k2 5} :saved-out {:k2 6} :control nil})
        no (store/handle-alarm s {:app-id :plisp/saver :saved-in {:k2 5} :saved-out {:k2 6}
                                  :control {:refuse :full}})]
    (is (= (st {:k2 6} []) (:state ok)))
    (is (= s (:state no)))
    (is (= [[:k2] :full] (:refused no)))
    (is (= [[:sys/store-refused :plisp/saver [:k2] :full]] (:notices no)))))

;; ------------------------------------------------- CRT1-T2: the hooks in plisp.runner.core

(defn- format-error? [t]
  (try (core/run-transcript t) false
       (catch clojure.lang.ExceptionInfo e (= :transcript/format (:type (ex-data e))))))

(def ^:private saver-t {:app 'plisp.saver.app/saver :paths ["apps/runner/test-apps/saver/src"]})

(deftest store-step-keys-need-the-double
  ;; §10.1: without a top-level :store, :evict, a step :store and :expect-store are format errors.
  (is (format-error? (assoc saver-t :steps [{:init {}} {:evict {}}])))
  (is (format-error? (assoc saver-t :steps [{:init {} :store {:refuse true}}])))
  (is (format-error? (assoc saver-t :steps [{:init {} :expect-store {}}])))
  (is (format-error? (assoc saver-t :store [] :steps [{:init {}}])) ":store is not a map")
  (is (format-error? (assoc saver-t :store {} :steps [{:init {} :store {:refuse "x"}}]))))

(deftest the-double-gives-saved
  ;; §10.1: :saved in the transcript's or a step's :cx is a format error with the double on.
  (is (format-error? (assoc saver-t :store {} :cx {:saved {}} :steps [{:init {}}])))
  (is (format-error? (assoc saver-t :store {} :steps [{:init {} :cx {:saved {}}}]))))

(deftest an-event-needs-a-live-model
  ;; §10.1: :evict and :alarm end the model.
  (is (format-error? (assoc saver-t :store {} :steps [{:init {}} {:evict {}} {:event [:noop]}])))
  (is (format-error? (assoc saver-t :store {} :steps [{:init {}} {:alarm {}} {:event [:noop]}])))
  (is (not (format-error? (assoc saver-t :store {}
                                 :steps [{:init {}} {:evict {}} {:init {}} {:event [:noop]}]))))
  ;; Without the double, the APR1 rule stands: an earlier :init is enough.
  (is (not (format-error? (assoc saver-t :steps [{:init {}} {:alarm {}} {:event [:noop]}])))))

(deftest without-the-double-nothing-changes
  (let [r (core/run-transcript (assoc saver-t :steps [{:init {}} {:event [:put :k1 1]}]))]
    (is (:pass? r))
    (is (every? #(not (contains? (:actual %) :store)) (:steps r)))))

(deftest held-events-run-before-the-resume-step
  ;; §10.5, §10.9: a :before entry, :synthetic n, listed before its step; the report says i.-n.
  (let [t (assoc saver-t :app 'plisp.saver.app/saver-react :store {}
                 :steps [{:init {}} {:event [:power/sleeping] :store {:refuse true}}
                         {:event [:app/resume] :expect {:model {:k1 nil :k2 nil :refusals [[[:k1 :k2] :refused]]}}
                          :expect-store {:before [[:store/refused [:k1 :k2] :refused]] :events []}}])
        r (core/run-transcript t)
        steps (:steps r)]
    (is (:pass? r) (core/report r))
    (is (= [[0 nil nil] [1 nil nil] [2 1 true] [2 nil nil]]
           (mapv (juxt :index :synthetic :before) steps)))
    (is (= {:event [:store/refused [:k1 :k2] :refused]} (:step (nth steps 2))))))

(deftest a-held-entry-that-crashes-stops-the-run
  ;; §10.9: the report names a held entry `step i.-n`; its error stops the run (§4), and its
  ;; step is skipped.
  (let [app {:id :t/crash :store {:k 8}
             :init (fn [_] [{} []])
             :update (fn [m [tag] _] (case tag
                                       :power/sleeping [m [[:store/put :k 1]]]
                                       :store/refused (throw (ex-info "boom" {}))
                                       [m []]))}
        r (core/run-transcript {:app app :paths [] :store {}
                                :steps [{:init {}} {:event [:power/sleeping] :store {:refuse true}}
                                        {:event [:app/resume]} {:event [:noop]}]})]
    (is (not (:pass? r)))
    (is (= [:pass :pass :fail :skipped :skipped] (mapv :status (:steps r))))
    (is (str/includes? (core/report r) "step 2.-1, app error :app/crash"))))

(def ^:private retry-app
  "Saves :k on [:put v]; on [:store/refused …] saves :j, which commits with the carry."
  {:id :t/retry :store {:k 16 :j 16}
   :init (fn [_] [{} []])
   :update (fn [m [tag v] _] (case tag
                               :put [m [[:store/put :k v]]]
                               :store/refused [m [[:store/put :j 1]]]
                               [m []]))})

(deftest a-synthetic-step-has-no-control
  ;; §10.4: synthetic steps never get a control: their transactions, with the carry, commit.
  (let [r (core/run-transcript {:app retry-app :paths [] :store {}
                                :steps [{:init {}} {:event [:put 5] :store {:refuse :full}
                                                    :expect-store {:events [[:store/refused [:k] :full]]
                                                                   :store {:k 5 :j 1} :carried []}}]})]
    (is (:pass? r) (core/report r))))

(deftest an-alarm-checks-its-keys
  ;; §10.8: the saved diff is checked as :store/put effects.
  (let [app {:id :t/alarm :store {:k 4}
             :init (fn [_] [{} []]) :update (fn [m _ _] [m []])
             :on-alarm (fn [s _] [(assoc s :bad 1) []])}
        big {:id :t/alarm :store {:k 4} :on-alarm (fn [s _] [(assoc s :k "far too long") []])}]
    (is (= :effect/not-allowed
           (get-in (core/run-transcript {:app app :paths [] :store {} :steps [{:alarm {}}]})
                   [:steps 0 :actual :error])))
    (is (= :effect/limit
           (get-in (core/run-transcript {:app big :paths [] :store {} :steps [{:alarm {}}]})
                   [:steps 0 :actual :error])))))

(deftest expect-store-is-compared-after-an-expected-app-error
  ;; CRT1-T8: a step with an app error AND :expect-store used to skip the store diff silently.
  (let [boom {:id :t/boom :store {:k 4}
              :init (fn [_] [{} []])
              :update (fn [m _ _] (throw (ex-info "boom" {})))}
        run (fn [expect-store]
              (core/run-transcript
               {:app boom :paths [] :store {}
                :steps [{:init {}}
                        {:event [:x] :expect {:error :app/crash} :expect-store expect-store}]}))]
    (is (:pass? (run {:events []})) "matches: the store saw no events")
    (let [r (run {:events [[:store/refused [:k] :full]]})]
      (is (not (:pass? r)) "a wrong :expect-store is no longer ignored")
      (is (contains? (get-in r [:steps 1 :diff]) :store/events)))))
